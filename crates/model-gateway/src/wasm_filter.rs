//! Zero-dependency, deterministic, fuel-metered WebAssembly 1.0 filter runtime
//! for `ModelGatewayService` (`vibex:gateway/filter@1.0.0`).
//!
//! Architectural invariants:
//! - **Zero-overhead fast path**: when no active plugin Wasm filters match a
//!   request's `(route_group, phase)`, the gateway performs zero Wasm execution
//!   and zero Canonical IR serialization — preserving 100% byte-for-byte
//!   passthrough.
//! - **Strict capability sandbox**: rejects all host imports except optional
//!   pure `env.vibex_log(ptr: i32, len: i32)` (no WASI, no filesystem, no
//!   network, no clocks, no threads).
//! - **Deterministic resource caps**: enforces hard linear memory ceiling
//!   (`PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES` = 256 pages = 16 MiB), hard call
//!   stack depth (128), hard value stack depth (4,096), and per-instruction
//!   fuel metering (`max_fuel`, default 500,000 instructions).
//! - **Portable & zero bloat**: pure safe Rust interpreter — works identically
//!   on Linux, macOS, Windows, and mobile targets with no JIT/W^X requirement
//!   and zero external runtime dependencies.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use serde::Deserialize;
use serde_json::json;
use vibex_config_switch::ActivePluginGatewayWasmFilter;
use vibex_core::{
    PLUGIN_GATEWAY_WASM_MAX_BYTES, PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES,
    PluginGatewayFilterFailureMode, PluginGatewayFilterPhase,
};

use crate::error::{GatewayError, GatewayResult};
use crate::ir::{CanonicalRequest, CanonicalResponse};
use crate::wire::WireProtocol;

const WASM_PAGE_SIZE: usize = 65_536;
const MAX_CALL_STACK_DEPTH: usize = 128;
const MAX_VALUE_STACK_LEN: usize = 4_096;
const MAX_FILTER_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_LOG_MESSAGE_BYTES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WasmFilterError {
    InvalidBinary(String),
    ForbiddenImport(String),
    MemoryLimitExceeded(String),
    MissingExport(String),
    FuelExhausted,
    Trap(String),
    InvalidDecision(String),
}

impl std::fmt::Display for WasmFilterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidBinary(m) => write!(f, "invalid Wasm binary: {m}"),
            Self::ForbiddenImport(m) => write!(f, "forbidden Wasm import: {m}"),
            Self::MemoryLimitExceeded(m) => write!(f, "Wasm memory limit exceeded: {m}"),
            Self::MissingExport(m) => write!(f, "missing Wasm export: {m}"),
            Self::FuelExhausted => write!(f, "Wasm filter exceeded deterministic fuel budget"),
            Self::Trap(m) => write!(f, "Wasm trap: {m}"),
            Self::InvalidDecision(m) => write!(f, "invalid Wasm filter decision JSON: {m}"),
        }
    }
}

/// Outcome of running the active Wasm request filter chain on a turn.
#[derive(Debug, Clone)]
pub struct RequestFilterOutcome {
    pub request: CanonicalRequest,
    pub mutated: bool,
}

/// Outcome of running the active Wasm response filter chain on a reply.
#[derive(Debug, Clone)]
pub struct ResponseFilterOutcome {
    pub response: CanonicalResponse,
    pub mutated: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum RawFilterDecision {
    Allow,
    Mutate {
        #[serde(default)]
        request: Option<Box<CanonicalRequest>>,
        #[serde(default)]
        response: Option<Box<CanonicalResponse>>,
    },
    Block {
        #[serde(default = "default_block_status")]
        status: u16,
        #[serde(default = "default_block_code")]
        code: String,
        #[serde(default = "default_block_message")]
        message: String,
    },
}

const fn default_block_status() -> u16 {
    403
}

fn default_block_code() -> String {
    "policy_blocked".to_owned()
}

fn default_block_message() -> String {
    "Request blocked by Model Gateway Wasm filter".to_owned()
}

/// Compiled, validated Wasm filter entry ready for deterministic invocation.
struct CompiledGatewayFilter {
    meta: ActivePluginGatewayWasmFilter,
    module: Arc<WasmModule>,
}

impl CompiledGatewayFilter {
    fn matches(&self, group_id: Option<&str>, phase: PluginGatewayFilterPhase) -> bool {
        if !self.meta.phases.contains(&phase) {
            return false;
        }
        if self.meta.route_groups.is_empty() {
            return true;
        }
        let Some(gid) = group_id else {
            return false;
        };
        self.meta
            .route_groups
            .iter()
            .any(|allowed| allowed == "*" || allowed == gid)
    }
}

/// Thread-safe, zero-overhead-when-empty chain of active plugin Wasm filters
/// hosted inside [`crate::ModelGatewayService`].
#[derive(Default)]
pub struct GatewayWasmFilterChain {
    filters: RwLock<Vec<CompiledGatewayFilter>>,
    module_cache: RwLock<HashMap<String, Arc<WasmModule>>>,
}

impl GatewayWasmFilterChain {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the active filter set, reusing pre-parsed [`WasmModule`]
    /// instances for any unchanged `wasm_sha256`.
    pub fn replace_filters(&self, active: Vec<ActivePluginGatewayWasmFilter>) {
        let mut compiled = Vec::with_capacity(active.len());
        let mut cache = self.module_cache.write().unwrap_or_else(|e| e.into_inner());
        let mut next_cache = HashMap::with_capacity(active.len());

        for meta in active {
            let module = if let Some(cached) = cache.get(&meta.wasm_sha256) {
                Arc::clone(cached)
            } else {
                match WasmModule::parse(&meta.wasm_bytes) {
                    Ok(parsed) => Arc::new(parsed),
                    Err(err) => {
                        tracing::warn!(
                            target: "vibex.model_gateway.wasm",
                            plugin_id = %meta.plugin_id,
                            filter_id = %meta.filter_id,
                            error = %err,
                            "skipping invalid gateway Wasm filter module"
                        );
                        continue;
                    }
                }
            };
            next_cache.insert(meta.wasm_sha256.clone(), Arc::clone(&module));
            compiled.push(CompiledGatewayFilter { meta, module });
        }

        *cache = next_cache;
        drop(cache);
        *self.filters.write().unwrap_or_else(|e| e.into_inner()) = compiled;
    }

    /// Returns `true` iff at least one active Wasm filter targets `(group_id, phase)`.
    ///
    /// Fast path: when empty, takes a single uncontended read lock and returns
    /// `false` with zero allocations so unmatched turns remain byte-for-byte
    /// passthrough.
    pub fn has_filters_for(&self, group_id: Option<&str>, phase: PluginGatewayFilterPhase) -> bool {
        let guard = self.filters.read().unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            return false;
        }
        guard.iter().any(|f| f.matches(group_id, phase))
    }

    /// Runs all matching Request-phase Wasm filters in deterministic priority order.
    pub fn apply_request_filters(
        &self,
        group_id: Option<&str>,
        inbound: WireProtocol,
        mut request: CanonicalRequest,
    ) -> GatewayResult<RequestFilterOutcome> {
        let matching: Vec<(ActivePluginGatewayWasmFilter, Arc<WasmModule>)> = {
            let guard = self.filters.read().unwrap_or_else(|e| e.into_inner());
            guard
                .iter()
                .filter(|f| f.matches(group_id, PluginGatewayFilterPhase::Request))
                .map(|f| (f.meta.clone(), Arc::clone(&f.module)))
                .collect()
        };
        if matching.is_empty() {
            return Ok(RequestFilterOutcome {
                request,
                mutated: false,
            });
        }

        let mut mutated = false;
        for (meta, module) in matching {
            let envelope = json!({
                "phase": "request",
                "routeGroup": group_id,
                "inboundProtocol": inbound.wire_protocol_id(),
                "settings": meta.settings,
                "request": request,
            });
            let input_bytes = serde_json::to_vec(&envelope).map_err(|err| {
                GatewayError::Internal(format!("failed to encode Wasm request envelope: {err}"))
            })?;
            match execute_wasm_filter_export(
                &module,
                "vibex_on_request",
                &input_bytes,
                meta.max_fuel,
            ) {
                Ok(RawFilterDecision::Allow) => {}
                Ok(RawFilterDecision::Mutate {
                    request: Some(next_req),
                    ..
                }) => {
                    request = *next_req;
                    mutated = true;
                }
                Ok(RawFilterDecision::Mutate { request: None, .. }) => {
                    if meta.failure_mode == PluginGatewayFilterFailureMode::FailClosed {
                        return Err(GatewayError::FilterBlocked {
                            status: 502,
                            code: "model_gateway_wasm_filter_invalid".to_owned(),
                            message: format!(
                                "Wasm filter `{}:{}` returned `mutate` without a `request` payload",
                                meta.plugin_id, meta.filter_id
                            ),
                        });
                    }
                    tracing::warn!(
                        target: "vibex.model_gateway.wasm",
                        plugin_id = %meta.plugin_id,
                        filter_id = %meta.filter_id,
                        "fail-open Wasm request filter returned mutate without request payload"
                    );
                }
                Ok(RawFilterDecision::Block {
                    status,
                    code,
                    message,
                }) => {
                    let clamped_status = status.clamp(400, 599);
                    return Err(GatewayError::FilterBlocked {
                        status: clamped_status,
                        code,
                        message,
                    });
                }
                Err(err) => {
                    if meta.failure_mode == PluginGatewayFilterFailureMode::FailClosed {
                        return Err(GatewayError::FilterBlocked {
                            status: 502,
                            code: "model_gateway_wasm_filter_trapped".to_owned(),
                            message: format!(
                                "Wasm filter `{}:{}` failed closed: {err}",
                                meta.plugin_id, meta.filter_id
                            ),
                        });
                    }
                    tracing::warn!(
                        target: "vibex.model_gateway.wasm",
                        plugin_id = %meta.plugin_id,
                        filter_id = %meta.filter_id,
                        error = %err,
                        "fail-open Wasm request filter trapped; forwarding unmodified request"
                    );
                }
            }
        }

        Ok(RequestFilterOutcome { request, mutated })
    }

    /// Runs all matching Response-phase Wasm filters in deterministic priority order.
    pub fn apply_response_filters(
        &self,
        group_id: Option<&str>,
        inbound: WireProtocol,
        mut response: CanonicalResponse,
    ) -> GatewayResult<ResponseFilterOutcome> {
        let matching: Vec<(ActivePluginGatewayWasmFilter, Arc<WasmModule>)> = {
            let guard = self.filters.read().unwrap_or_else(|e| e.into_inner());
            guard
                .iter()
                .filter(|f| f.matches(group_id, PluginGatewayFilterPhase::Response))
                .map(|f| (f.meta.clone(), Arc::clone(&f.module)))
                .collect()
        };
        if matching.is_empty() {
            return Ok(ResponseFilterOutcome {
                response,
                mutated: false,
            });
        }

        let mut mutated = false;
        for (meta, module) in matching {
            let envelope = json!({
                "phase": "response",
                "routeGroup": group_id,
                "inboundProtocol": inbound.wire_protocol_id(),
                "settings": meta.settings,
                "response": response,
            });
            let input_bytes = serde_json::to_vec(&envelope).map_err(|err| {
                GatewayError::Internal(format!("failed to encode Wasm response envelope: {err}"))
            })?;
            match execute_wasm_filter_export(
                &module,
                "vibex_on_response",
                &input_bytes,
                meta.max_fuel,
            ) {
                Ok(RawFilterDecision::Allow) => {}
                Ok(RawFilterDecision::Mutate {
                    response: Some(next_resp),
                    ..
                }) => {
                    response = *next_resp;
                    mutated = true;
                }
                Ok(RawFilterDecision::Mutate { response: None, .. }) => {
                    if meta.failure_mode == PluginGatewayFilterFailureMode::FailClosed {
                        return Err(GatewayError::FilterBlocked {
                            status: 502,
                            code: "model_gateway_wasm_filter_invalid".to_owned(),
                            message: format!(
                                "Wasm filter `{}:{}` returned `mutate` without a `response` payload",
                                meta.plugin_id, meta.filter_id
                            ),
                        });
                    }
                }
                Ok(RawFilterDecision::Block {
                    status,
                    code,
                    message,
                }) => {
                    let clamped_status = status.clamp(400, 599);
                    return Err(GatewayError::FilterBlocked {
                        status: clamped_status,
                        code,
                        message,
                    });
                }
                Err(err) => {
                    if meta.failure_mode == PluginGatewayFilterFailureMode::FailClosed {
                        return Err(GatewayError::FilterBlocked {
                            status: 502,
                            code: "model_gateway_wasm_filter_trapped".to_owned(),
                            message: format!(
                                "Wasm filter `{}:{}` failed closed: {err}",
                                meta.plugin_id, meta.filter_id
                            ),
                        });
                    }
                    tracing::warn!(
                        target: "vibex.model_gateway.wasm",
                        plugin_id = %meta.plugin_id,
                        filter_id = %meta.filter_id,
                        error = %err,
                        "fail-open Wasm response filter trapped; forwarding unmodified response"
                    );
                }
            }
        }

        Ok(ResponseFilterOutcome { response, mutated })
    }
}

fn execute_wasm_filter_export(
    module: &Arc<WasmModule>,
    export_name: &str,
    input_bytes: &[u8],
    max_fuel: u64,
) -> Result<RawFilterDecision, WasmFilterError> {
    let mut inst = WasmInstance::instantiate(module, max_fuel)?;
    let alloc_fn = module
        .exported_func("vibex_alloc")
        .ok_or_else(|| WasmFilterError::MissingExport("vibex_alloc".to_owned()))?;
    let handler_fn = module
        .exported_func(export_name)
        .ok_or_else(|| WasmFilterError::MissingExport(export_name.to_owned()))?;

    let input_len = i32::try_from(input_bytes.len())
        .map_err(|_| WasmFilterError::Trap("input envelope exceeds i32 length".to_owned()))?;
    let alloc_res = inst.call_func(alloc_fn, &[WasmVal::I32(input_len)])?;
    let Some(WasmVal::I32(ptr_i32)) = alloc_res.first().copied() else {
        return Err(WasmFilterError::Trap(
            "vibex_alloc must return an i32 pointer".to_owned(),
        ));
    };
    let ptr = usize::try_from(ptr_i32)
        .map_err(|_| WasmFilterError::Trap("vibex_alloc returned negative pointer".to_owned()))?;
    inst.write_memory(ptr, input_bytes)?;

    let handler_res = inst.call_func(
        handler_fn,
        &[WasmVal::I32(ptr_i32), WasmVal::I32(input_len)],
    )?;
    let Some(WasmVal::I64(packed_i64)) = handler_res.first().copied() else {
        return Err(WasmFilterError::Trap(format!(
            "`{export_name}` must return packed i64 (ptr<<32 | len)"
        )));
    };
    let packed = packed_i64 as u64;
    if packed == 0 {
        return Ok(RawFilterDecision::Allow);
    }
    let out_ptr = (packed >> 32) as usize;
    let out_len = (packed & 0xFFFF_FFFF) as usize;
    if out_len == 0 {
        return Ok(RawFilterDecision::Allow);
    }
    if out_len > MAX_FILTER_OUTPUT_BYTES {
        return Err(WasmFilterError::InvalidDecision(format!(
            "decision payload ({out_len} bytes) exceeds limit ({MAX_FILTER_OUTPUT_BYTES} bytes)"
        )));
    }
    let out_bytes = inst.read_memory(out_ptr, out_len)?;
    serde_json::from_slice::<RawFilterDecision>(out_bytes)
        .map_err(|err| WasmFilterError::InvalidDecision(err.to_string()))
}

// ===========================================================================
// Pure-Rust WebAssembly Core 1.0 (+ sign-ext + bulk-memory + nontrapping-fptoint)
// Binary Decoder & Fuel-Metered Bytecode Interpreter
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValType {
    I32,
    I64,
    F32,
    F64,
}

impl ValType {
    fn from_byte(b: u8) -> Result<Self, WasmFilterError> {
        match b {
            0x7F => Ok(Self::I32),
            0x7E => Ok(Self::I64),
            0x7D => Ok(Self::F32),
            0x7C => Ok(Self::F64),
            other => Err(WasmFilterError::InvalidBinary(format!(
                "unsupported value type 0x{other:02x}"
            ))),
        }
    }

    fn zero(self) -> WasmVal {
        match self {
            Self::I32 => WasmVal::I32(0),
            Self::I64 => WasmVal::I64(0),
            Self::F32 => WasmVal::F32(0.0),
            Self::F64 => WasmVal::F64(0.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum WasmVal {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
}

impl WasmVal {
    fn as_i32(self) -> Result<i32, WasmFilterError> {
        match self {
            Self::I32(v) => Ok(v),
            _ => Err(WasmFilterError::Trap(
                "type mismatch: expected i32".to_owned(),
            )),
        }
    }
    fn as_i64(self) -> Result<i64, WasmFilterError> {
        match self {
            Self::I64(v) => Ok(v),
            _ => Err(WasmFilterError::Trap(
                "type mismatch: expected i64".to_owned(),
            )),
        }
    }
    fn as_f32(self) -> Result<f32, WasmFilterError> {
        match self {
            Self::F32(v) => Ok(v),
            _ => Err(WasmFilterError::Trap(
                "type mismatch: expected f32".to_owned(),
            )),
        }
    }
    fn as_f64(self) -> Result<f64, WasmFilterError> {
        match self {
            Self::F64(v) => Ok(v),
            _ => Err(WasmFilterError::Trap(
                "type mismatch: expected f64".to_owned(),
            )),
        }
    }
}

#[derive(Debug, Clone)]
struct FuncType {
    params: Vec<ValType>,
    results: Vec<ValType>,
}

#[derive(Debug, Clone)]
enum HostImportKind {
    VibexLog,
}

#[derive(Debug, Clone)]
struct GlobalDef {
    mutable: bool,
    init: WasmVal,
}

#[derive(Debug, Clone)]
struct DataSegment {
    offset: usize,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
struct ElementSegment {
    offset: usize,
    func_indices: Vec<u32>,
}

#[derive(Debug, Clone)]
struct FuncBody {
    type_idx: u32,
    locals: Vec<ValType>,
    code: Vec<Instr>,
}

#[derive(Debug, Clone)]
enum BlockArity {
    Empty,
    Single,
    TypeIdx(u32),
}

#[derive(Debug, Clone)]
enum Instr {
    Unreachable,
    Nop,
    Block {
        arity: BlockArity,
        end_pc: usize,
    },
    Loop {
        arity: BlockArity,
        end_pc: usize,
    },
    If {
        arity: BlockArity,
        else_pc: Option<usize>,
        end_pc: usize,
    },
    Else {
        end_pc: usize,
    },
    End,
    Br(u32),
    BrIf(u32),
    BrTable {
        targets: Vec<u32>,
        default: u32,
    },
    Return,
    Call(u32),
    CallIndirect(u32),
    Drop,
    Select,
    LocalGet(u32),
    LocalSet(u32),
    LocalTee(u32),
    GlobalGet(u32),
    GlobalSet(u32),
    I32Load(u32),
    I64Load(u32),
    F32Load(u32),
    F64Load(u32),
    I32Load8S(u32),
    I32Load8U(u32),
    I32Load16S(u32),
    I32Load16U(u32),
    I64Load8S(u32),
    I64Load8U(u32),
    I64Load16S(u32),
    I64Load16U(u32),
    I64Load32S(u32),
    I64Load32U(u32),
    I32Store(u32),
    I64Store(u32),
    F32Store(u32),
    F64Store(u32),
    I32Store8(u32),
    I32Store16(u32),
    I64Store8(u32),
    I64Store16(u32),
    I64Store32(u32),
    MemorySize,
    MemoryGrow,
    MemoryCopy,
    MemoryFill,
    I32Const(i32),
    I64Const(i64),
    F32Const(f32),
    F64Const(f64),
    // i32 comparisons & ops
    I32Eqz,
    I32Eq,
    I32Ne,
    I32LtS,
    I32LtU,
    I32GtS,
    I32GtU,
    I32LeS,
    I32LeU,
    I32GeS,
    I32GeU,
    // i64 comparisons
    I64Eqz,
    I64Eq,
    I64Ne,
    I64LtS,
    I64LtU,
    I64GtS,
    I64GtU,
    I64LeS,
    I64LeU,
    I64GeS,
    I64GeU,
    // f32 comparisons
    F32Eq,
    F32Ne,
    F32Lt,
    F32Gt,
    F32Le,
    F32Ge,
    // f64 comparisons
    F64Eq,
    F64Ne,
    F64Lt,
    F64Gt,
    F64Le,
    F64Ge,
    // i32 arithmetic & bitwise
    I32Clz,
    I32Ctz,
    I32Popcnt,
    I32Add,
    I32Sub,
    I32Mul,
    I32DivS,
    I32DivU,
    I32RemS,
    I32RemU,
    I32And,
    I32Or,
    I32Xor,
    I32Shl,
    I32ShrS,
    I32ShrU,
    I32Rotl,
    I32Rotr,
    // i64 arithmetic & bitwise
    I64Clz,
    I64Ctz,
    I64Popcnt,
    I64Add,
    I64Sub,
    I64Mul,
    I64DivS,
    I64DivU,
    I64RemS,
    I64RemU,
    I64And,
    I64Or,
    I64Xor,
    I64Shl,
    I64ShrS,
    I64ShrU,
    I64Rotl,
    I64Rotr,
    // f32 ops
    F32Abs,
    F32Neg,
    F32Ceil,
    F32Floor,
    F32Trunc,
    F32Nearest,
    F32Sqrt,
    F32Add,
    F32Sub,
    F32Mul,
    F32Div,
    F32Min,
    F32Max,
    F32Copysign,
    // f64 ops
    F64Abs,
    F64Neg,
    F64Ceil,
    F64Floor,
    F64Trunc,
    F64Nearest,
    F64Sqrt,
    F64Add,
    F64Sub,
    F64Mul,
    F64Div,
    F64Min,
    F64Max,
    F64Copysign,
    // conversions & sign extensions
    I32WrapI64,
    I32TruncF32S,
    I32TruncF32U,
    I32TruncF64S,
    I32TruncF64U,
    I64ExtendI32S,
    I64ExtendI32U,
    I64TruncF32S,
    I64TruncF32U,
    I64TruncF64S,
    I64TruncF64U,
    F32ConvertI32S,
    F32ConvertI32U,
    F32ConvertI64S,
    F32ConvertI64U,
    F32DemoteF64,
    F64ConvertI32S,
    F64ConvertI32U,
    F64ConvertI64S,
    F64ConvertI64U,
    F64PromoteF32,
    I32ReinterpretF32,
    I64ReinterpretF64,
    F32ReinterpretI32,
    F64ReinterpretI64,
    I32Extend8S,
    I32Extend16S,
    I64Extend8S,
    I64Extend16S,
    I64Extend32S,
    I32TruncSatF32S,
    I32TruncSatF32U,
    I32TruncSatF64S,
    I32TruncSatF64U,
    I64TruncSatF32S,
    I64TruncSatF32U,
    I64TruncSatF64S,
    I64TruncSatF64U,
}

#[derive(Debug)]
struct WasmModule {
    types: Vec<FuncType>,
    imports: Vec<(u32, HostImportKind)>,
    functions: Vec<FuncBody>,
    exports_func: HashMap<String, u32>,
    mem_min_pages: u32,
    mem_max_pages: u32,
    table_min: u32,
    globals: Vec<GlobalDef>,
    elements: Vec<ElementSegment>,
    data_segments: Vec<DataSegment>,
    start_func: Option<u32>,
}

impl WasmModule {
    fn exported_func(&self, name: &str) -> Option<u32> {
        self.exports_func.get(name).copied()
    }

    fn func_type_for_idx(&self, func_idx: u32) -> Result<&FuncType, WasmFilterError> {
        let idx = func_idx as usize;
        let type_idx = if idx < self.imports.len() {
            self.imports[idx].0
        } else {
            let local_idx = idx - self.imports.len();
            self.functions
                .get(local_idx)
                .ok_or_else(|| WasmFilterError::Trap(format!("invalid function index {func_idx}")))?
                .type_idx
        };
        self.types
            .get(type_idx as usize)
            .ok_or_else(|| WasmFilterError::Trap(format!("invalid type index {type_idx}")))
    }

    fn block_result_arity(&self, arity: &BlockArity) -> usize {
        match arity {
            BlockArity::Empty => 0,
            BlockArity::Single => 1,
            BlockArity::TypeIdx(idx) => self
                .types
                .get(*idx as usize)
                .map_or(0, |ty| ty.results.len()),
        }
    }

    fn block_param_arity(&self, arity: &BlockArity) -> usize {
        match arity {
            BlockArity::Empty | BlockArity::Single => 0,
            BlockArity::TypeIdx(idx) => self
                .types
                .get(*idx as usize)
                .map_or(0, |ty| ty.params.len()),
        }
    }

    fn parse(bytes: &[u8]) -> Result<Self, WasmFilterError> {
        if bytes.len() > PLUGIN_GATEWAY_WASM_MAX_BYTES {
            return Err(WasmFilterError::InvalidBinary(format!(
                "module exceeds maximum size ({} > {PLUGIN_GATEWAY_WASM_MAX_BYTES})",
                bytes.len()
            )));
        }
        if bytes.len() < 8 || &bytes[0..4] != b"\0asm" || bytes[4..8] != [1, 0, 0, 0] {
            return Err(WasmFilterError::InvalidBinary(
                "missing WebAssembly 1.0 magic/version header".to_owned(),
            ));
        }

        let mut reader = ByteReader::new(&bytes[8..]);
        let mut types = Vec::new();
        let mut imports = Vec::new();
        let mut func_type_indices = Vec::new();
        let mut functions = Vec::new();
        let mut exports_func = HashMap::new();
        let mut has_memory_export = false;
        let mut mem_min_pages = 0u32;
        let mut mem_max_pages = PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES;
        let mut has_memory = false;
        let mut table_min = 0u32;
        let mut globals = Vec::new();
        let mut elements = Vec::new();
        let mut data_segments = Vec::new();
        let mut start_func = None;

        while !reader.is_eof() {
            let section_id = reader.read_u8()?;
            let section_len = reader.read_u32_leb()? as usize;
            let sec_bytes = reader.read_slice(section_len)?;
            let mut sec = ByteReader::new(sec_bytes);

            match section_id {
                // Custom section
                0 => {}
                // Type section
                1 => {
                    let count = sec.read_u32_leb()?;
                    for _ in 0..count {
                        let tag = sec.read_u8()?;
                        if tag != 0x60 {
                            return Err(WasmFilterError::InvalidBinary(format!(
                                "expected functype 0x60, got 0x{tag:02x}"
                            )));
                        }
                        let p_count = sec.read_u32_leb()?;
                        let mut params = Vec::with_capacity(p_count as usize);
                        for _ in 0..p_count {
                            params.push(ValType::from_byte(sec.read_u8()?)?);
                        }
                        let r_count = sec.read_u32_leb()?;
                        let mut results = Vec::with_capacity(r_count as usize);
                        for _ in 0..r_count {
                            results.push(ValType::from_byte(sec.read_u8()?)?);
                        }
                        types.push(FuncType { params, results });
                    }
                }
                // Import section (strictly forbids everything except optional `env.vibex_log`)
                2 => {
                    let count = sec.read_u32_leb()?;
                    for _ in 0..count {
                        let module = sec.read_name()?;
                        let name = sec.read_name()?;
                        let kind = sec.read_u8()?;
                        if kind == 0 && module == "env" && name == "vibex_log" {
                            let type_idx = sec.read_u32_leb()?;
                            imports.push((type_idx, HostImportKind::VibexLog));
                        } else {
                            return Err(WasmFilterError::ForbiddenImport(format!(
                                "`{module}.{name}` (kind {kind}) is not permitted in sandboxed gateway filters"
                            )));
                        }
                    }
                }
                // Function section
                3 => {
                    let count = sec.read_u32_leb()?;
                    for _ in 0..count {
                        func_type_indices.push(sec.read_u32_leb()?);
                    }
                }
                // Table section
                4 => {
                    let count = sec.read_u32_leb()?;
                    for _ in 0..count {
                        let _elem_type = sec.read_u8()?;
                        let (min, _max) = sec.read_limits()?;
                        table_min = table_min.max(min);
                    }
                }
                // Memory section
                5 => {
                    let count = sec.read_u32_leb()?;
                    if count > 1 {
                        return Err(WasmFilterError::InvalidBinary(
                            "multiple linear memories are not supported".to_owned(),
                        ));
                    }
                    if count == 1 {
                        let (min, max) = sec.read_limits()?;
                        if min > PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES {
                            return Err(WasmFilterError::MemoryLimitExceeded(format!(
                                "initial memory {min} pages exceeds limit {PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES}"
                            )));
                        }
                        has_memory = true;
                        mem_min_pages = min;
                        mem_max_pages = max
                            .unwrap_or(PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES)
                            .min(PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES);
                    }
                }
                // Global section
                6 => {
                    let count = sec.read_u32_leb()?;
                    for _ in 0..count {
                        let val_type = ValType::from_byte(sec.read_u8()?)?;
                        let mutable = sec.read_u8()? == 1;
                        let init = parse_const_expr(&mut sec, val_type, &globals)?;
                        globals.push(GlobalDef { mutable, init });
                    }
                }
                // Export section
                7 => {
                    let count = sec.read_u32_leb()?;
                    for _ in 0..count {
                        let name = sec.read_name()?.to_owned();
                        let kind = sec.read_u8()?;
                        let idx = sec.read_u32_leb()?;
                        match kind {
                            0 => {
                                exports_func.insert(name, idx);
                            }
                            2 if name == "memory" => {
                                has_memory_export = true;
                            }
                            _ => {}
                        }
                    }
                }
                // Start section
                8 => {
                    start_func = Some(sec.read_u32_leb()?);
                }
                // Element section
                9 => {
                    let count = sec.read_u32_leb()?;
                    for _ in 0..count {
                        let flags = sec.read_u32_leb()?;
                        if flags != 0 {
                            return Err(WasmFilterError::InvalidBinary(format!(
                                "unsupported element segment flags {flags}"
                            )));
                        }
                        let offset_val = parse_const_expr(&mut sec, ValType::I32, &globals)?;
                        let offset = usize::try_from(offset_val.as_i32()?).map_err(|_| {
                            WasmFilterError::InvalidBinary("negative element offset".to_owned())
                        })?;
                        let fn_count = sec.read_u32_leb()?;
                        let mut func_indices = Vec::with_capacity(fn_count as usize);
                        for _ in 0..fn_count {
                            func_indices.push(sec.read_u32_leb()?);
                        }
                        elements.push(ElementSegment {
                            offset,
                            func_indices,
                        });
                    }
                }
                // Code section
                10 => {
                    let count = sec.read_u32_leb()?;
                    if count as usize != func_type_indices.len() {
                        return Err(WasmFilterError::InvalidBinary(
                            "code section count does not match function section".to_owned(),
                        ));
                    }
                    for &type_idx in &func_type_indices {
                        let body_len = sec.read_u32_leb()? as usize;
                        let body_bytes = sec.read_slice(body_len)?;
                        let mut br = ByteReader::new(body_bytes);
                        let local_groups = br.read_u32_leb()?;
                        let mut locals = Vec::new();
                        for _ in 0..local_groups {
                            let n = br.read_u32_leb()? as usize;
                            let vt = ValType::from_byte(br.read_u8()?)?;
                            if locals.len().saturating_add(n) > 4_096 {
                                return Err(WasmFilterError::InvalidBinary(
                                    "too many locals in function".to_owned(),
                                ));
                            }
                            for _ in 0..n {
                                locals.push(vt);
                            }
                        }
                        let code = decode_instructions(&mut br)?;
                        functions.push(FuncBody {
                            type_idx,
                            locals,
                            code,
                        });
                    }
                }
                // Data section
                11 => {
                    let count = sec.read_u32_leb()?;
                    for _ in 0..count {
                        let flags = sec.read_u32_leb()?;
                        match flags {
                            0 => {
                                let offset_val =
                                    parse_const_expr(&mut sec, ValType::I32, &globals)?;
                                let offset =
                                    usize::try_from(offset_val.as_i32()?).map_err(|_| {
                                        WasmFilterError::InvalidBinary(
                                            "negative data offset".to_owned(),
                                        )
                                    })?;
                                let len = sec.read_u32_leb()? as usize;
                                let seg_bytes = sec.read_slice(len)?.to_vec();
                                data_segments.push(DataSegment {
                                    offset,
                                    bytes: seg_bytes,
                                });
                            }
                            1 => {
                                // Passive data segment (skip safely).
                                let len = sec.read_u32_leb()? as usize;
                                let _ = sec.read_slice(len)?;
                            }
                            _ => {
                                return Err(WasmFilterError::InvalidBinary(format!(
                                    "unsupported data segment flags {flags}"
                                )));
                            }
                        }
                    }
                }
                // DataCount section
                12 => {
                    let _ = sec.read_u32_leb()?;
                }
                other => {
                    return Err(WasmFilterError::InvalidBinary(format!(
                        "unsupported Wasm section id {other}"
                    )));
                }
            }
        }

        if !has_memory || !has_memory_export {
            return Err(WasmFilterError::MissingExport("memory".to_owned()));
        }

        Ok(Self {
            types,
            imports,
            functions,
            exports_func,
            mem_min_pages,
            mem_max_pages,
            table_min,
            globals,
            elements,
            data_segments,
            start_func,
        })
    }
}

struct ByteReader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn read_u8(&mut self) -> Result<u8, WasmFilterError> {
        let &b = self
            .bytes
            .get(self.pos)
            .ok_or_else(|| WasmFilterError::InvalidBinary("unexpected EOF".to_owned()))?;
        self.pos += 1;
        Ok(b)
    }

    fn read_slice(&mut self, len: usize) -> Result<&'a [u8], WasmFilterError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| WasmFilterError::InvalidBinary("slice length overflow".to_owned()))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| WasmFilterError::InvalidBinary("unexpected EOF in slice".to_owned()))?;
        self.pos = end;
        Ok(slice)
    }

    fn read_name(&mut self) -> Result<&'a str, WasmFilterError> {
        let len = self.read_u32_leb()? as usize;
        let bytes = self.read_slice(len)?;
        std::str::from_utf8(bytes)
            .map_err(|_| WasmFilterError::InvalidBinary("invalid UTF-8 name".to_owned()))
    }

    fn read_u32_leb(&mut self) -> Result<u32, WasmFilterError> {
        let mut result = 0u32;
        let mut shift = 0u32;
        for _ in 0..5 {
            let b = self.read_u8()?;
            result |= u32::from(b & 0x7F)
                .checked_shl(shift)
                .ok_or_else(|| WasmFilterError::InvalidBinary("u32 LEB128 overflow".to_owned()))?;
            if (b & 0x80) == 0 {
                return Ok(result);
            }
            shift += 7;
        }
        Err(WasmFilterError::InvalidBinary(
            "u32 LEB128 exceeds 5 bytes".to_owned(),
        ))
    }

    fn read_i32_leb(&mut self) -> Result<i32, WasmFilterError> {
        let mut result = 0i64;
        let mut shift = 0u32;
        for _ in 0..5 {
            let b = self.read_u8()?;
            result |= i64::from(b & 0x7F) << shift;
            shift += 7;
            if (b & 0x80) == 0 {
                if shift < 32 && (b & 0x40) != 0 {
                    result |= !0i64 << shift;
                }
                return Ok(result as i32);
            }
        }
        Err(WasmFilterError::InvalidBinary(
            "i32 LEB128 exceeds 5 bytes".to_owned(),
        ))
    }

    fn read_i64_leb(&mut self) -> Result<i64, WasmFilterError> {
        let mut result = 0i64;
        let mut shift = 0u32;
        for _ in 0..10 {
            let b = self.read_u8()?;
            result |= i64::from(b & 0x7F).wrapping_shl(shift);
            shift += 7;
            if (b & 0x80) == 0 {
                if shift < 64 && (b & 0x40) != 0 {
                    result |= !0i64 << shift;
                }
                return Ok(result);
            }
        }
        Err(WasmFilterError::InvalidBinary(
            "i64 LEB128 exceeds 10 bytes".to_owned(),
        ))
    }

    fn read_f32(&mut self) -> Result<f32, WasmFilterError> {
        let slice = self.read_slice(4)?;
        Ok(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    fn read_f64(&mut self) -> Result<f64, WasmFilterError> {
        let slice = self.read_slice(8)?;
        Ok(f64::from_le_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ]))
    }

    fn read_limits(&mut self) -> Result<(u32, Option<u32>), WasmFilterError> {
        let flags = self.read_u8()?;
        let min = self.read_u32_leb()?;
        let max = if (flags & 0x01) != 0 {
            Some(self.read_u32_leb()?)
        } else {
            None
        };
        Ok((min, max))
    }

    fn read_memarg_offset(&mut self) -> Result<u32, WasmFilterError> {
        let _align = self.read_u32_leb()?;
        self.read_u32_leb()
    }

    fn read_block_type(&mut self) -> Result<BlockArity, WasmFilterError> {
        let peek = *self
            .bytes
            .get(self.pos)
            .ok_or_else(|| WasmFilterError::InvalidBinary("EOF reading blocktype".to_owned()))?;
        match peek {
            0x40 => {
                self.pos += 1;
                Ok(BlockArity::Empty)
            }
            0x7C..=0x7F => {
                self.pos += 1;
                Ok(BlockArity::Single)
            }
            _ => {
                let raw = self.read_i32_leb()?;
                let idx = u32::try_from(raw).map_err(|_| {
                    WasmFilterError::InvalidBinary(format!("invalid blocktype {raw}"))
                })?;
                Ok(BlockArity::TypeIdx(idx))
            }
        }
    }
}

fn parse_const_expr(
    reader: &mut ByteReader<'_>,
    expected: ValType,
    globals: &[GlobalDef],
) -> Result<WasmVal, WasmFilterError> {
    let op = reader.read_u8()?;
    let val = match op {
        0x41 => WasmVal::I32(reader.read_i32_leb()?),
        0x42 => WasmVal::I64(reader.read_i64_leb()?),
        0x43 => WasmVal::F32(reader.read_f32()?),
        0x44 => WasmVal::F64(reader.read_f64()?),
        0x23 => {
            let idx = reader.read_u32_leb()? as usize;
            globals
                .get(idx)
                .ok_or_else(|| {
                    WasmFilterError::InvalidBinary("const global.get out of range".to_owned())
                })?
                .init
        }
        other => {
            return Err(WasmFilterError::InvalidBinary(format!(
                "unsupported const expr opcode 0x{other:02x}"
            )));
        }
    };
    let end = reader.read_u8()?;
    if end != 0x0B {
        return Err(WasmFilterError::InvalidBinary(
            "const expr missing 0x0B end".to_owned(),
        ));
    }
    let _ = expected;
    Ok(val)
}

enum OpenBlock {
    Block(usize),
    Loop(usize),
    If {
        if_pc: usize,
        else_pc: Option<usize>,
    },
}

fn decode_instructions(reader: &mut ByteReader<'_>) -> Result<Vec<Instr>, WasmFilterError> {
    let mut out = Vec::new();
    let mut open_blocks: Vec<OpenBlock> = Vec::new();

    while !reader.is_eof() {
        let op = reader.read_u8()?;
        let instr = match op {
            0x00 => Instr::Unreachable,
            0x01 => Instr::Nop,
            0x02 => {
                let arity = reader.read_block_type()?;
                let pc = out.len();
                open_blocks.push(OpenBlock::Block(pc));
                Instr::Block { arity, end_pc: 0 }
            }
            0x03 => {
                let arity = reader.read_block_type()?;
                let pc = out.len();
                open_blocks.push(OpenBlock::Loop(pc));
                Instr::Loop { arity, end_pc: 0 }
            }
            0x04 => {
                let arity = reader.read_block_type()?;
                let pc = out.len();
                open_blocks.push(OpenBlock::If {
                    if_pc: pc,
                    else_pc: None,
                });
                Instr::If {
                    arity,
                    else_pc: None,
                    end_pc: 0,
                }
            }
            0x05 => {
                let pc = out.len();
                match open_blocks.last_mut() {
                    Some(OpenBlock::If { if_pc, else_pc }) if else_pc.is_none() => {
                        *else_pc = Some(pc);
                        if let Instr::If { else_pc: slot, .. } = &mut out[*if_pc] {
                            *slot = Some(pc);
                        }
                    }
                    _ => {
                        return Err(WasmFilterError::InvalidBinary(
                            "unexpected `else` without matching `if`".to_owned(),
                        ));
                    }
                }
                Instr::Else { end_pc: 0 }
            }
            0x0B => {
                let pc = out.len();
                if let Some(block) = open_blocks.pop() {
                    match block {
                        OpenBlock::Block(start) => {
                            if let Instr::Block { end_pc, .. } = &mut out[start] {
                                *end_pc = pc;
                            }
                        }
                        OpenBlock::Loop(start) => {
                            if let Instr::Loop { end_pc, .. } = &mut out[start] {
                                *end_pc = pc;
                            }
                        }
                        OpenBlock::If { if_pc, else_pc } => {
                            if let Instr::If { end_pc, .. } = &mut out[if_pc] {
                                *end_pc = pc;
                            }
                            if let Some(epc) = else_pc
                                && let Instr::Else { end_pc } = &mut out[epc]
                            {
                                *end_pc = pc;
                            }
                        }
                    }
                }
                Instr::End
            }
            0x0C => Instr::Br(reader.read_u32_leb()?),
            0x0D => Instr::BrIf(reader.read_u32_leb()?),
            0x0E => {
                let count = reader.read_u32_leb()?;
                let mut targets = Vec::with_capacity(count as usize);
                for _ in 0..count {
                    targets.push(reader.read_u32_leb()?);
                }
                let default = reader.read_u32_leb()?;
                Instr::BrTable { targets, default }
            }
            0x0F => Instr::Return,
            0x10 => Instr::Call(reader.read_u32_leb()?),
            0x11 => {
                let type_idx = reader.read_u32_leb()?;
                let _table_idx = reader.read_u32_leb()?;
                Instr::CallIndirect(type_idx)
            }
            0x1A => Instr::Drop,
            0x1B => Instr::Select,
            0x1C => {
                let count = reader.read_u32_leb()?;
                for _ in 0..count {
                    let _ = reader.read_u8()?;
                }
                Instr::Select
            }
            0x20 => Instr::LocalGet(reader.read_u32_leb()?),
            0x21 => Instr::LocalSet(reader.read_u32_leb()?),
            0x22 => Instr::LocalTee(reader.read_u32_leb()?),
            0x23 => Instr::GlobalGet(reader.read_u32_leb()?),
            0x24 => Instr::GlobalSet(reader.read_u32_leb()?),
            0x28 => Instr::I32Load(reader.read_memarg_offset()?),
            0x29 => Instr::I64Load(reader.read_memarg_offset()?),
            0x2A => Instr::F32Load(reader.read_memarg_offset()?),
            0x2B => Instr::F64Load(reader.read_memarg_offset()?),
            0x2C => Instr::I32Load8S(reader.read_memarg_offset()?),
            0x2D => Instr::I32Load8U(reader.read_memarg_offset()?),
            0x2E => Instr::I32Load16S(reader.read_memarg_offset()?),
            0x2F => Instr::I32Load16U(reader.read_memarg_offset()?),
            0x30 => Instr::I64Load8S(reader.read_memarg_offset()?),
            0x31 => Instr::I64Load8U(reader.read_memarg_offset()?),
            0x32 => Instr::I64Load16S(reader.read_memarg_offset()?),
            0x33 => Instr::I64Load16U(reader.read_memarg_offset()?),
            0x34 => Instr::I64Load32S(reader.read_memarg_offset()?),
            0x35 => Instr::I64Load32U(reader.read_memarg_offset()?),
            0x36 => Instr::I32Store(reader.read_memarg_offset()?),
            0x37 => Instr::I64Store(reader.read_memarg_offset()?),
            0x38 => Instr::F32Store(reader.read_memarg_offset()?),
            0x39 => Instr::F64Store(reader.read_memarg_offset()?),
            0x3A => Instr::I32Store8(reader.read_memarg_offset()?),
            0x3B => Instr::I32Store16(reader.read_memarg_offset()?),
            0x3C => Instr::I64Store8(reader.read_memarg_offset()?),
            0x3D => Instr::I64Store16(reader.read_memarg_offset()?),
            0x3E => Instr::I64Store32(reader.read_memarg_offset()?),
            0x3F => {
                let _mem_idx = reader.read_u8()?;
                Instr::MemorySize
            }
            0x40 => {
                let _mem_idx = reader.read_u8()?;
                Instr::MemoryGrow
            }
            0x41 => Instr::I32Const(reader.read_i32_leb()?),
            0x42 => Instr::I64Const(reader.read_i64_leb()?),
            0x43 => Instr::F32Const(reader.read_f32()?),
            0x44 => Instr::F64Const(reader.read_f64()?),
            0x45 => Instr::I32Eqz,
            0x46 => Instr::I32Eq,
            0x47 => Instr::I32Ne,
            0x48 => Instr::I32LtS,
            0x49 => Instr::I32LtU,
            0x4A => Instr::I32GtS,
            0x4B => Instr::I32GtU,
            0x4C => Instr::I32LeS,
            0x4D => Instr::I32LeU,
            0x4E => Instr::I32GeS,
            0x4F => Instr::I32GeU,
            0x50 => Instr::I64Eqz,
            0x51 => Instr::I64Eq,
            0x52 => Instr::I64Ne,
            0x53 => Instr::I64LtS,
            0x54 => Instr::I64LtU,
            0x55 => Instr::I64GtS,
            0x56 => Instr::I64GtU,
            0x57 => Instr::I64LeS,
            0x58 => Instr::I64LeU,
            0x59 => Instr::I64GeS,
            0x5A => Instr::I64GeU,
            0x5B => Instr::F32Eq,
            0x5C => Instr::F32Ne,
            0x5D => Instr::F32Lt,
            0x5E => Instr::F32Gt,
            0x5F => Instr::F32Le,
            0x60 => Instr::F32Ge,
            0x61 => Instr::F64Eq,
            0x62 => Instr::F64Ne,
            0x63 => Instr::F64Lt,
            0x64 => Instr::F64Gt,
            0x65 => Instr::F64Le,
            0x66 => Instr::F64Ge,
            0x67 => Instr::I32Clz,
            0x68 => Instr::I32Ctz,
            0x69 => Instr::I32Popcnt,
            0x6A => Instr::I32Add,
            0x6B => Instr::I32Sub,
            0x6C => Instr::I32Mul,
            0x6D => Instr::I32DivS,
            0x6E => Instr::I32DivU,
            0x6F => Instr::I32RemS,
            0x70 => Instr::I32RemU,
            0x71 => Instr::I32And,
            0x72 => Instr::I32Or,
            0x73 => Instr::I32Xor,
            0x74 => Instr::I32Shl,
            0x75 => Instr::I32ShrS,
            0x76 => Instr::I32ShrU,
            0x77 => Instr::I32Rotl,
            0x78 => Instr::I32Rotr,
            0x79 => Instr::I64Clz,
            0x7A => Instr::I64Ctz,
            0x7B => Instr::I64Popcnt,
            0x7C => Instr::I64Add,
            0x7D => Instr::I64Sub,
            0x7E => Instr::I64Mul,
            0x7F => Instr::I64DivS,
            0x80 => Instr::I64DivU,
            0x81 => Instr::I64RemS,
            0x82 => Instr::I64RemU,
            0x83 => Instr::I64And,
            0x84 => Instr::I64Or,
            0x85 => Instr::I64Xor,
            0x86 => Instr::I64Shl,
            0x87 => Instr::I64ShrS,
            0x88 => Instr::I64ShrU,
            0x89 => Instr::I64Rotl,
            0x8A => Instr::I64Rotr,
            0x8B => Instr::F32Abs,
            0x8C => Instr::F32Neg,
            0x8D => Instr::F32Ceil,
            0x8E => Instr::F32Floor,
            0x8F => Instr::F32Trunc,
            0x90 => Instr::F32Nearest,
            0x91 => Instr::F32Sqrt,
            0x92 => Instr::F32Add,
            0x93 => Instr::F32Sub,
            0x94 => Instr::F32Mul,
            0x95 => Instr::F32Div,
            0x96 => Instr::F32Min,
            0x97 => Instr::F32Max,
            0x98 => Instr::F32Copysign,
            0x99 => Instr::F64Abs,
            0x9A => Instr::F64Neg,
            0x9B => Instr::F64Ceil,
            0x9C => Instr::F64Floor,
            0x9D => Instr::F64Trunc,
            0x9E => Instr::F64Nearest,
            0x9F => Instr::F64Sqrt,
            0xA0 => Instr::F64Add,
            0xA1 => Instr::F64Sub,
            0xA2 => Instr::F64Mul,
            0xA3 => Instr::F64Div,
            0xA4 => Instr::F64Min,
            0xA5 => Instr::F64Max,
            0xA6 => Instr::F64Copysign,
            0xA7 => Instr::I32WrapI64,
            0xA8 => Instr::I32TruncF32S,
            0xA9 => Instr::I32TruncF32U,
            0xAA => Instr::I32TruncF64S,
            0xAB => Instr::I32TruncF64U,
            0xAC => Instr::I64ExtendI32S,
            0xAD => Instr::I64ExtendI32U,
            0xAE => Instr::I64TruncF32S,
            0xAF => Instr::I64TruncF32U,
            0xB0 => Instr::I64TruncF64S,
            0xB1 => Instr::I64TruncF64U,
            0xB2 => Instr::F32ConvertI32S,
            0xB3 => Instr::F32ConvertI32U,
            0xB4 => Instr::F32ConvertI64S,
            0xB5 => Instr::F32ConvertI64U,
            0xB6 => Instr::F32DemoteF64,
            0xB7 => Instr::F64ConvertI32S,
            0xB8 => Instr::F64ConvertI32U,
            0xB9 => Instr::F64ConvertI64S,
            0xBA => Instr::F64ConvertI64U,
            0xBB => Instr::F64PromoteF32,
            0xBC => Instr::I32ReinterpretF32,
            0xBD => Instr::I64ReinterpretF64,
            0xBE => Instr::F32ReinterpretI32,
            0xBF => Instr::F64ReinterpretI64,
            0xC0 => Instr::I32Extend8S,
            0xC1 => Instr::I32Extend16S,
            0xC2 => Instr::I64Extend8S,
            0xC3 => Instr::I64Extend16S,
            0xC4 => Instr::I64Extend32S,
            0xFC => {
                let sub = reader.read_u32_leb()?;
                match sub {
                    0 => Instr::I32TruncSatF32S,
                    1 => Instr::I32TruncSatF32U,
                    2 => Instr::I32TruncSatF64S,
                    3 => Instr::I32TruncSatF64U,
                    4 => Instr::I64TruncSatF32S,
                    5 => Instr::I64TruncSatF32U,
                    6 => Instr::I64TruncSatF64S,
                    7 => Instr::I64TruncSatF64U,
                    10 => {
                        let _dst = reader.read_u8()?;
                        let _src = reader.read_u8()?;
                        Instr::MemoryCopy
                    }
                    11 => {
                        let _dst = reader.read_u8()?;
                        Instr::MemoryFill
                    }
                    other => {
                        return Err(WasmFilterError::InvalidBinary(format!(
                            "unsupported 0xFC sub-opcode {other}"
                        )));
                    }
                }
            }
            other => {
                return Err(WasmFilterError::InvalidBinary(format!(
                    "unsupported Wasm opcode 0x{other:02x}"
                )));
            }
        };
        out.push(instr);
    }

    if !open_blocks.is_empty() {
        return Err(WasmFilterError::InvalidBinary(
            "unclosed structured control block in function".to_owned(),
        ));
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct Label {
    is_loop: bool,
    branch_pc: usize,
    arity: usize,
    stack_height: usize,
}

struct WasmInstance<'a> {
    module: &'a WasmModule,
    memory: Vec<u8>,
    globals: Vec<WasmVal>,
    table: Vec<Option<u32>>,
    fuel_remaining: u64,
    call_depth: usize,
}

impl<'a> WasmInstance<'a> {
    fn instantiate(module: &'a WasmModule, max_fuel: u64) -> Result<Self, WasmFilterError> {
        let initial_bytes = (module.mem_min_pages as usize)
            .checked_mul(WASM_PAGE_SIZE)
            .ok_or_else(|| {
                WasmFilterError::MemoryLimitExceeded("initial size overflow".to_owned())
            })?;
        let mut memory = vec![0u8; initial_bytes];
        for seg in &module.data_segments {
            let end = seg
                .offset
                .checked_add(seg.bytes.len())
                .ok_or_else(|| WasmFilterError::Trap("data segment offset overflow".to_owned()))?;
            if end > memory.len() {
                return Err(WasmFilterError::Trap(
                    "data segment out of bounds of initial memory".to_owned(),
                ));
            }
            memory[seg.offset..end].copy_from_slice(&seg.bytes);
        }

        let mut table = vec![None; module.table_min as usize];
        for elem in &module.elements {
            let end = elem.offset.saturating_add(elem.func_indices.len());
            if end > table.len() {
                table.resize(end, None);
            }
            for (i, &fn_idx) in elem.func_indices.iter().enumerate() {
                table[elem.offset + i] = Some(fn_idx);
            }
        }

        let globals = module.globals.iter().map(|g| g.init).collect();
        let mut inst = Self {
            module,
            memory,
            globals,
            table,
            fuel_remaining: max_fuel,
            call_depth: 0,
        };
        if let Some(start) = module.start_func {
            inst.call_func(start, &[])?;
        }
        Ok(inst)
    }

    fn consume_fuel(&mut self, amount: u64) -> Result<(), WasmFilterError> {
        if self.fuel_remaining < amount {
            self.fuel_remaining = 0;
            return Err(WasmFilterError::FuelExhausted);
        }
        self.fuel_remaining -= amount;
        Ok(())
    }

    fn write_memory(&mut self, offset: usize, data: &[u8]) -> Result<(), WasmFilterError> {
        let end = offset
            .checked_add(data.len())
            .ok_or_else(|| WasmFilterError::Trap("memory write address overflow".to_owned()))?;
        if end > self.memory.len() {
            return Err(WasmFilterError::Trap(
                "memory write out of bounds".to_owned(),
            ));
        }
        self.memory[offset..end].copy_from_slice(data);
        Ok(())
    }

    fn read_memory(&self, offset: usize, len: usize) -> Result<&[u8], WasmFilterError> {
        let end = offset
            .checked_add(len)
            .ok_or_else(|| WasmFilterError::Trap("memory read address overflow".to_owned()))?;
        self.memory
            .get(offset..end)
            .ok_or_else(|| WasmFilterError::Trap("memory read out of bounds".to_owned()))
    }

    fn effective_addr(
        &self,
        base: i32,
        offset: u32,
        width: usize,
    ) -> Result<usize, WasmFilterError> {
        let addr = (base as u32 as u64)
            .checked_add(u64::from(offset))
            .ok_or_else(|| WasmFilterError::Trap("effective address overflow".to_owned()))?;
        let end = addr
            .checked_add(width as u64)
            .ok_or_else(|| WasmFilterError::Trap("effective end overflow".to_owned()))?;
        if end > self.memory.len() as u64 {
            return Err(WasmFilterError::Trap(
                "memory access out of bounds".to_owned(),
            ));
        }
        Ok(addr as usize)
    }

    fn call_func(
        &mut self,
        func_idx: u32,
        args: &[WasmVal],
    ) -> Result<Vec<WasmVal>, WasmFilterError> {
        if self.call_depth >= MAX_CALL_STACK_DEPTH {
            return Err(WasmFilterError::Trap("call stack exhausted".to_owned()));
        }
        self.consume_fuel(1)?;

        let idx = func_idx as usize;
        if idx < self.module.imports.len() {
            return match self.module.imports[idx].1 {
                HostImportKind::VibexLog => {
                    if args.len() == 2 {
                        let ptr = args[0].as_i32()? as u32 as usize;
                        let len = (args[1].as_i32()? as u32 as usize).min(MAX_LOG_MESSAGE_BYTES);
                        if let Ok(bytes) = self.read_memory(ptr, len) {
                            let msg = String::from_utf8_lossy(bytes);
                            tracing::debug!(target: "vibex.model_gateway.wasm.guest", "{msg}");
                        }
                    }
                    Ok(Vec::new())
                }
            };
        }

        let local_idx = idx - self.module.imports.len();
        let body = self
            .module
            .functions
            .get(local_idx)
            .ok_or_else(|| WasmFilterError::Trap(format!("unknown function {func_idx}")))?;
        let func_type = self.module.func_type_for_idx(func_idx)?;
        if args.len() != func_type.params.len() {
            return Err(WasmFilterError::Trap(
                "function argument count mismatch".to_owned(),
            ));
        }

        let mut locals = Vec::with_capacity(args.len() + body.locals.len());
        locals.extend_from_slice(args);
        for &vt in &body.locals {
            locals.push(vt.zero());
        }

        let result_arity = func_type.results.len();
        let mut stack: Vec<WasmVal> = Vec::with_capacity(64);
        let mut labels: Vec<Label> = vec![Label {
            is_loop: false,
            branch_pc: body.code.len(),
            arity: result_arity,
            stack_height: 0,
        }];

        self.call_depth += 1;
        let run_res = self.exec_body(
            &body.code,
            &mut locals,
            &mut stack,
            &mut labels,
            result_arity,
        );
        self.call_depth -= 1;
        run_res
    }

    fn exec_body(
        &mut self,
        code: &[Instr],
        locals: &mut [WasmVal],
        stack: &mut Vec<WasmVal>,
        labels: &mut Vec<Label>,
        result_arity: usize,
    ) -> Result<Vec<WasmVal>, WasmFilterError> {
        let mut pc = 0usize;

        while pc < code.len() {
            self.consume_fuel(1)?;
            if stack.len() > MAX_VALUE_STACK_LEN {
                return Err(WasmFilterError::Trap("value stack overflow".to_owned()));
            }
            match &code[pc] {
                Instr::Unreachable => {
                    return Err(WasmFilterError::Trap("unreachable executed".to_owned()));
                }
                Instr::Nop => pc += 1,
                Instr::Block { arity, end_pc } => {
                    let params = self.module.block_param_arity(arity);
                    let results = self.module.block_result_arity(arity);
                    labels.push(Label {
                        is_loop: false,
                        branch_pc: *end_pc + 1,
                        arity: results,
                        stack_height: stack.len().saturating_sub(params),
                    });
                    pc += 1;
                }
                Instr::Loop { arity, .. } => {
                    let params = self.module.block_param_arity(arity);
                    labels.push(Label {
                        is_loop: true,
                        branch_pc: pc + 1,
                        arity: params,
                        stack_height: stack.len().saturating_sub(params),
                    });
                    pc += 1;
                }
                Instr::If {
                    arity,
                    else_pc,
                    end_pc,
                } => {
                    let cond = pop_val(stack)?.as_i32()?;
                    let params = self.module.block_param_arity(arity);
                    let results = self.module.block_result_arity(arity);
                    if cond != 0 {
                        labels.push(Label {
                            is_loop: false,
                            branch_pc: *end_pc + 1,
                            arity: results,
                            stack_height: stack.len().saturating_sub(params),
                        });
                        pc += 1;
                    } else if let Some(epc) = else_pc {
                        labels.push(Label {
                            is_loop: false,
                            branch_pc: *end_pc + 1,
                            arity: results,
                            stack_height: stack.len().saturating_sub(params),
                        });
                        pc = *epc + 1;
                    } else {
                        pc = *end_pc + 1;
                    }
                }
                Instr::Else { end_pc } => {
                    labels.pop();
                    pc = *end_pc + 1;
                }
                Instr::End => {
                    labels.pop();
                    if labels.is_empty() {
                        break;
                    }
                    pc += 1;
                }
                Instr::Br(depth) => {
                    if let Some(next_pc) = perform_branch(*depth, stack, labels)? {
                        pc = next_pc;
                    } else {
                        break;
                    }
                }
                Instr::BrIf(depth) => {
                    let cond = pop_val(stack)?.as_i32()?;
                    if cond != 0 {
                        if let Some(next_pc) = perform_branch(*depth, stack, labels)? {
                            pc = next_pc;
                        } else {
                            break;
                        }
                    } else {
                        pc += 1;
                    }
                }
                Instr::BrTable { targets, default } => {
                    let idx = pop_val(stack)?.as_i32()? as u32 as usize;
                    let depth = targets.get(idx).copied().unwrap_or(*default);
                    if let Some(next_pc) = perform_branch(depth, stack, labels)? {
                        pc = next_pc;
                    } else {
                        break;
                    }
                }
                Instr::Return => break,
                Instr::Call(fn_idx) => {
                    let ftype = self.module.func_type_for_idx(*fn_idx)?;
                    let n = ftype.params.len();
                    let args = pop_n(stack, n)?;
                    let results = self.call_func(*fn_idx, &args)?;
                    stack.extend(results);
                    pc += 1;
                }
                Instr::CallIndirect(type_idx) => {
                    let table_idx = pop_val(stack)?.as_i32()? as u32 as usize;
                    let fn_idx = self
                        .table
                        .get(table_idx)
                        .and_then(|slot| *slot)
                        .ok_or_else(|| {
                            WasmFilterError::Trap(
                                "call_indirect uninitialized table element".to_owned(),
                            )
                        })?;
                    let expected =
                        self.module.types.get(*type_idx as usize).ok_or_else(|| {
                            WasmFilterError::Trap("invalid indirect type".to_owned())
                        })?;
                    let actual = self.module.func_type_for_idx(fn_idx)?;
                    if expected.params != actual.params || expected.results != actual.results {
                        return Err(WasmFilterError::Trap(
                            "call_indirect signature mismatch".to_owned(),
                        ));
                    }
                    let args = pop_n(stack, actual.params.len())?;
                    let results = self.call_func(fn_idx, &args)?;
                    stack.extend(results);
                    pc += 1;
                }
                Instr::Drop => {
                    pop_val(stack)?;
                    pc += 1;
                }
                Instr::Select => {
                    let c = pop_val(stack)?.as_i32()?;
                    let val2 = pop_val(stack)?;
                    let val1 = pop_val(stack)?;
                    stack.push(if c != 0 { val1 } else { val2 });
                    pc += 1;
                }
                Instr::LocalGet(idx) => {
                    let &v = locals.get(*idx as usize).ok_or_else(|| {
                        WasmFilterError::Trap("local.get out of bounds".to_owned())
                    })?;
                    stack.push(v);
                    pc += 1;
                }
                Instr::LocalSet(idx) => {
                    let v = pop_val(stack)?;
                    let slot = locals.get_mut(*idx as usize).ok_or_else(|| {
                        WasmFilterError::Trap("local.set out of bounds".to_owned())
                    })?;
                    *slot = v;
                    pc += 1;
                }
                Instr::LocalTee(idx) => {
                    let v = *stack
                        .last()
                        .ok_or_else(|| WasmFilterError::Trap("stack underflow".to_owned()))?;
                    let slot = locals.get_mut(*idx as usize).ok_or_else(|| {
                        WasmFilterError::Trap("local.tee out of bounds".to_owned())
                    })?;
                    *slot = v;
                    pc += 1;
                }
                Instr::GlobalGet(idx) => {
                    let &v = self.globals.get(*idx as usize).ok_or_else(|| {
                        WasmFilterError::Trap("global.get out of bounds".to_owned())
                    })?;
                    stack.push(v);
                    pc += 1;
                }
                Instr::GlobalSet(idx) => {
                    let v = pop_val(stack)?;
                    let def = self.module.globals.get(*idx as usize).ok_or_else(|| {
                        WasmFilterError::Trap("global.set out of bounds".to_owned())
                    })?;
                    if !def.mutable {
                        return Err(WasmFilterError::Trap(
                            "cannot mutate immutable global".to_owned(),
                        ));
                    }
                    self.globals[*idx as usize] = v;
                    pc += 1;
                }
                // Loads
                Instr::I32Load(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 4)?;
                    let v = i32::from_le_bytes(self.memory[addr..addr + 4].try_into().unwrap());
                    stack.push(WasmVal::I32(v));
                    pc += 1;
                }
                Instr::I64Load(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 8)?;
                    let v = i64::from_le_bytes(self.memory[addr..addr + 8].try_into().unwrap());
                    stack.push(WasmVal::I64(v));
                    pc += 1;
                }
                Instr::F32Load(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 4)?;
                    let v = f32::from_le_bytes(self.memory[addr..addr + 4].try_into().unwrap());
                    stack.push(WasmVal::F32(v));
                    pc += 1;
                }
                Instr::F64Load(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 8)?;
                    let v = f64::from_le_bytes(self.memory[addr..addr + 8].try_into().unwrap());
                    stack.push(WasmVal::F64(v));
                    pc += 1;
                }
                Instr::I32Load8S(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 1)?;
                    stack.push(WasmVal::I32(i32::from(self.memory[addr] as i8)));
                    pc += 1;
                }
                Instr::I32Load8U(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 1)?;
                    stack.push(WasmVal::I32(i32::from(self.memory[addr])));
                    pc += 1;
                }
                Instr::I32Load16S(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 2)?;
                    let v = i16::from_le_bytes([self.memory[addr], self.memory[addr + 1]]);
                    stack.push(WasmVal::I32(i32::from(v)));
                    pc += 1;
                }
                Instr::I32Load16U(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 2)?;
                    let v = u16::from_le_bytes([self.memory[addr], self.memory[addr + 1]]);
                    stack.push(WasmVal::I32(i32::from(v)));
                    pc += 1;
                }
                Instr::I64Load8S(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 1)?;
                    stack.push(WasmVal::I64(i64::from(self.memory[addr] as i8)));
                    pc += 1;
                }
                Instr::I64Load8U(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 1)?;
                    stack.push(WasmVal::I64(i64::from(self.memory[addr])));
                    pc += 1;
                }
                Instr::I64Load16S(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 2)?;
                    let v = i16::from_le_bytes([self.memory[addr], self.memory[addr + 1]]);
                    stack.push(WasmVal::I64(i64::from(v)));
                    pc += 1;
                }
                Instr::I64Load16U(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 2)?;
                    let v = u16::from_le_bytes([self.memory[addr], self.memory[addr + 1]]);
                    stack.push(WasmVal::I64(i64::from(v)));
                    pc += 1;
                }
                Instr::I64Load32S(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 4)?;
                    let v = i32::from_le_bytes(self.memory[addr..addr + 4].try_into().unwrap());
                    stack.push(WasmVal::I64(i64::from(v)));
                    pc += 1;
                }
                Instr::I64Load32U(off) => {
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 4)?;
                    let v = u32::from_le_bytes(self.memory[addr..addr + 4].try_into().unwrap());
                    stack.push(WasmVal::I64(i64::from(v)));
                    pc += 1;
                }
                // Stores
                Instr::I32Store(off) => {
                    let val = pop_val(stack)?.as_i32()?;
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 4)?;
                    self.memory[addr..addr + 4].copy_from_slice(&val.to_le_bytes());
                    pc += 1;
                }
                Instr::I64Store(off) => {
                    let val = pop_val(stack)?.as_i64()?;
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 8)?;
                    self.memory[addr..addr + 8].copy_from_slice(&val.to_le_bytes());
                    pc += 1;
                }
                Instr::F32Store(off) => {
                    let val = pop_val(stack)?.as_f32()?;
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 4)?;
                    self.memory[addr..addr + 4].copy_from_slice(&val.to_le_bytes());
                    pc += 1;
                }
                Instr::F64Store(off) => {
                    let val = pop_val(stack)?.as_f64()?;
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 8)?;
                    self.memory[addr..addr + 8].copy_from_slice(&val.to_le_bytes());
                    pc += 1;
                }
                Instr::I32Store8(off) => {
                    let val = pop_val(stack)?.as_i32()? as u8;
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 1)?;
                    self.memory[addr] = val;
                    pc += 1;
                }
                Instr::I32Store16(off) => {
                    let val = (pop_val(stack)?.as_i32()? as u16).to_le_bytes();
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 2)?;
                    self.memory[addr..addr + 2].copy_from_slice(&val);
                    pc += 1;
                }
                Instr::I64Store8(off) => {
                    let val = pop_val(stack)?.as_i64()? as u8;
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 1)?;
                    self.memory[addr] = val;
                    pc += 1;
                }
                Instr::I64Store16(off) => {
                    let val = (pop_val(stack)?.as_i64()? as u16).to_le_bytes();
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 2)?;
                    self.memory[addr..addr + 2].copy_from_slice(&val);
                    pc += 1;
                }
                Instr::I64Store32(off) => {
                    let val = (pop_val(stack)?.as_i64()? as u32).to_le_bytes();
                    let base = pop_val(stack)?.as_i32()?;
                    let addr = self.effective_addr(base, *off, 4)?;
                    self.memory[addr..addr + 4].copy_from_slice(&val);
                    pc += 1;
                }
                Instr::MemorySize => {
                    stack.push(WasmVal::I32((self.memory.len() / WASM_PAGE_SIZE) as i32));
                    pc += 1;
                }
                Instr::MemoryGrow => {
                    self.consume_fuel(64)?;
                    let delta = pop_val(stack)?.as_i32()? as u32;
                    let cur_pages = (self.memory.len() / WASM_PAGE_SIZE) as u32;
                    let max_allowed = self
                        .module
                        .mem_max_pages
                        .min(PLUGIN_GATEWAY_WASM_MAX_MEMORY_PAGES);
                    if let Some(new_pages) = cur_pages.checked_add(delta)
                        && new_pages <= max_allowed
                    {
                        self.memory.resize((new_pages as usize) * WASM_PAGE_SIZE, 0);
                        stack.push(WasmVal::I32(cur_pages as i32));
                    } else {
                        stack.push(WasmVal::I32(-1));
                    }
                    pc += 1;
                }
                Instr::MemoryCopy => {
                    let len = pop_val(stack)?.as_i32()? as u32 as usize;
                    let src = pop_val(stack)?.as_i32()? as u32 as usize;
                    let dst = pop_val(stack)?.as_i32()? as u32 as usize;
                    self.consume_fuel((len / 64) as u64)?;
                    let src_end = src.checked_add(len).ok_or_else(|| {
                        WasmFilterError::Trap("memory.copy src overflow".to_owned())
                    })?;
                    let dst_end = dst.checked_add(len).ok_or_else(|| {
                        WasmFilterError::Trap("memory.copy dst overflow".to_owned())
                    })?;
                    if src_end > self.memory.len() || dst_end > self.memory.len() {
                        return Err(WasmFilterError::Trap(
                            "memory.copy out of bounds".to_owned(),
                        ));
                    }
                    self.memory.copy_within(src..src_end, dst);
                    pc += 1;
                }
                Instr::MemoryFill => {
                    let len = pop_val(stack)?.as_i32()? as u32 as usize;
                    let val = pop_val(stack)?.as_i32()? as u8;
                    let dst = pop_val(stack)?.as_i32()? as u32 as usize;
                    self.consume_fuel((len / 64) as u64)?;
                    let dst_end = dst.checked_add(len).ok_or_else(|| {
                        WasmFilterError::Trap("memory.fill dst overflow".to_owned())
                    })?;
                    if dst_end > self.memory.len() {
                        return Err(WasmFilterError::Trap(
                            "memory.fill out of bounds".to_owned(),
                        ));
                    }
                    self.memory[dst..dst_end].fill(val);
                    pc += 1;
                }
                // Constants
                Instr::I32Const(v) => {
                    stack.push(WasmVal::I32(*v));
                    pc += 1;
                }
                Instr::I64Const(v) => {
                    stack.push(WasmVal::I64(*v));
                    pc += 1;
                }
                Instr::F32Const(v) => {
                    stack.push(WasmVal::F32(*v));
                    pc += 1;
                }
                Instr::F64Const(v) => {
                    stack.push(WasmVal::F64(*v));
                    pc += 1;
                }
                other => {
                    exec_numeric_op(other, stack)?;
                    pc += 1;
                }
            }
        }

        if stack.len() < result_arity {
            return Err(WasmFilterError::Trap(
                "insufficient return values on stack".to_owned(),
            ));
        }
        let split_at = stack.len() - result_arity;
        Ok(stack.split_off(split_at))
    }
}

fn pop_val(stack: &mut Vec<WasmVal>) -> Result<WasmVal, WasmFilterError> {
    stack
        .pop()
        .ok_or_else(|| WasmFilterError::Trap("value stack underflow".to_owned()))
}

fn pop_n(stack: &mut Vec<WasmVal>, n: usize) -> Result<Vec<WasmVal>, WasmFilterError> {
    if stack.len() < n {
        return Err(WasmFilterError::Trap("value stack underflow".to_owned()));
    }
    let start = stack.len() - n;
    Ok(stack.split_off(start))
}

fn perform_branch(
    depth: u32,
    stack: &mut Vec<WasmVal>,
    labels: &mut Vec<Label>,
) -> Result<Option<usize>, WasmFilterError> {
    let d = depth as usize;
    if d >= labels.len() {
        return Err(WasmFilterError::Trap(
            "branch depth out of bounds".to_owned(),
        ));
    }
    let target_idx = labels.len() - 1 - d;
    let target = labels[target_idx].clone();
    let keep = pop_n(stack, target.arity)?;
    stack.truncate(target.stack_height);
    stack.extend(keep);

    if target_idx == 0 {
        labels.clear();
        return Ok(None);
    }
    if target.is_loop {
        labels.truncate(target_idx + 1);
    } else {
        labels.truncate(target_idx);
    }
    Ok(Some(target.branch_pc))
}

fn exec_numeric_op(op: &Instr, stack: &mut Vec<WasmVal>) -> Result<(), WasmFilterError> {
    macro_rules! bin_i32 {
        ($f:expr) => {{
            let b = pop_val(stack)?.as_i32()?;
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I32($f(a, b)));
        }};
    }
    macro_rules! cmp_i32 {
        ($f:expr) => {{
            let b = pop_val(stack)?.as_i32()?;
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I32(i32::from($f(a, b))));
        }};
    }
    macro_rules! bin_i64 {
        ($f:expr) => {{
            let b = pop_val(stack)?.as_i64()?;
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I64($f(a, b)));
        }};
    }
    macro_rules! cmp_i64 {
        ($f:expr) => {{
            let b = pop_val(stack)?.as_i64()?;
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I32(i32::from($f(a, b))));
        }};
    }
    macro_rules! bin_f32 {
        ($f:expr) => {{
            let b = pop_val(stack)?.as_f32()?;
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::F32($f(a, b)));
        }};
    }
    macro_rules! bin_f64 {
        ($f:expr) => {{
            let b = pop_val(stack)?.as_f64()?;
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::F64($f(a, b)));
        }};
    }

    match op {
        Instr::I32Eqz => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I32(i32::from(a == 0)));
        }
        Instr::I32Eq => cmp_i32!(|a, b| a == b),
        Instr::I32Ne => cmp_i32!(|a, b| a != b),
        Instr::I32LtS => cmp_i32!(|a, b| a < b),
        Instr::I32LtU => cmp_i32!(|a: i32, b: i32| (a as u32) < (b as u32)),
        Instr::I32GtS => cmp_i32!(|a, b| a > b),
        Instr::I32GtU => cmp_i32!(|a: i32, b: i32| (a as u32) > (b as u32)),
        Instr::I32LeS => cmp_i32!(|a, b| a <= b),
        Instr::I32LeU => cmp_i32!(|a: i32, b: i32| (a as u32) <= (b as u32)),
        Instr::I32GeS => cmp_i32!(|a, b| a >= b),
        Instr::I32GeU => cmp_i32!(|a: i32, b: i32| (a as u32) >= (b as u32)),

        Instr::I64Eqz => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I32(i32::from(a == 0)));
        }
        Instr::I64Eq => cmp_i64!(|a, b| a == b),
        Instr::I64Ne => cmp_i64!(|a, b| a != b),
        Instr::I64LtS => cmp_i64!(|a, b| a < b),
        Instr::I64LtU => cmp_i64!(|a: i64, b: i64| (a as u64) < (b as u64)),
        Instr::I64GtS => cmp_i64!(|a, b| a > b),
        Instr::I64GtU => cmp_i64!(|a: i64, b: i64| (a as u64) > (b as u64)),
        Instr::I64LeS => cmp_i64!(|a, b| a <= b),
        Instr::I64LeU => cmp_i64!(|a: i64, b: i64| (a as u64) <= (b as u64)),
        Instr::I64GeS => cmp_i64!(|a, b| a >= b),
        Instr::I64GeU => cmp_i64!(|a: i64, b: i64| (a as u64) >= (b as u64)),

        Instr::F32Eq => {
            let b = pop_val(stack)?.as_f32()?;
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I32(i32::from(a == b)));
        }
        Instr::F32Ne => {
            let b = pop_val(stack)?.as_f32()?;
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I32(i32::from(a != b)));
        }
        Instr::F32Lt => {
            let b = pop_val(stack)?.as_f32()?;
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I32(i32::from(a < b)));
        }
        Instr::F32Gt => {
            let b = pop_val(stack)?.as_f32()?;
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I32(i32::from(a > b)));
        }
        Instr::F32Le => {
            let b = pop_val(stack)?.as_f32()?;
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I32(i32::from(a <= b)));
        }
        Instr::F32Ge => {
            let b = pop_val(stack)?.as_f32()?;
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I32(i32::from(a >= b)));
        }
        Instr::F64Eq => {
            let b = pop_val(stack)?.as_f64()?;
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I32(i32::from(a == b)));
        }
        Instr::F64Ne => {
            let b = pop_val(stack)?.as_f64()?;
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I32(i32::from(a != b)));
        }
        Instr::F64Lt => {
            let b = pop_val(stack)?.as_f64()?;
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I32(i32::from(a < b)));
        }
        Instr::F64Gt => {
            let b = pop_val(stack)?.as_f64()?;
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I32(i32::from(a > b)));
        }
        Instr::F64Le => {
            let b = pop_val(stack)?.as_f64()?;
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I32(i32::from(a <= b)));
        }
        Instr::F64Ge => {
            let b = pop_val(stack)?.as_f64()?;
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I32(i32::from(a >= b)));
        }

        Instr::I32Clz => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I32(a.leading_zeros() as i32));
        }
        Instr::I32Ctz => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I32(a.trailing_zeros() as i32));
        }
        Instr::I32Popcnt => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I32(a.count_ones() as i32));
        }
        Instr::I32Add => bin_i32!(i32::wrapping_add),
        Instr::I32Sub => bin_i32!(i32::wrapping_sub),
        Instr::I32Mul => bin_i32!(i32::wrapping_mul),
        Instr::I32DivS => {
            let b = pop_val(stack)?.as_i32()?;
            let a = pop_val(stack)?.as_i32()?;
            if b == 0 || (a == i32::MIN && b == -1) {
                return Err(WasmFilterError::Trap("i32.div_s trap".to_owned()));
            }
            stack.push(WasmVal::I32(a.wrapping_div(b)));
        }
        Instr::I32DivU => {
            let b = pop_val(stack)?.as_i32()? as u32;
            let a = pop_val(stack)?.as_i32()? as u32;
            if b == 0 {
                return Err(WasmFilterError::Trap("i32.div_u divide by zero".to_owned()));
            }
            stack.push(WasmVal::I32((a / b) as i32));
        }
        Instr::I32RemS => {
            let b = pop_val(stack)?.as_i32()?;
            let a = pop_val(stack)?.as_i32()?;
            if b == 0 {
                return Err(WasmFilterError::Trap("i32.rem_s divide by zero".to_owned()));
            }
            stack.push(WasmVal::I32(if a == i32::MIN && b == -1 {
                0
            } else {
                a.wrapping_rem(b)
            }));
        }
        Instr::I32RemU => {
            let b = pop_val(stack)?.as_i32()? as u32;
            let a = pop_val(stack)?.as_i32()? as u32;
            if b == 0 {
                return Err(WasmFilterError::Trap("i32.rem_u divide by zero".to_owned()));
            }
            stack.push(WasmVal::I32((a % b) as i32));
        }
        Instr::I32And => bin_i32!(|a, b| a & b),
        Instr::I32Or => bin_i32!(|a, b| a | b),
        Instr::I32Xor => bin_i32!(|a, b| a ^ b),
        Instr::I32Shl => bin_i32!(|a: i32, b: i32| a.wrapping_shl(b as u32)),
        Instr::I32ShrS => bin_i32!(|a: i32, b: i32| a.wrapping_shr(b as u32)),
        Instr::I32ShrU => bin_i32!(|a: i32, b: i32| ((a as u32).wrapping_shr(b as u32)) as i32),
        Instr::I32Rotl => bin_i32!(|a: i32, b: i32| a.rotate_left((b as u32) & 31)),
        Instr::I32Rotr => bin_i32!(|a: i32, b: i32| a.rotate_right((b as u32) & 31)),

        Instr::I64Clz => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I64(i64::from(a.leading_zeros())));
        }
        Instr::I64Ctz => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I64(i64::from(a.trailing_zeros())));
        }
        Instr::I64Popcnt => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I64(i64::from(a.count_ones())));
        }
        Instr::I64Add => bin_i64!(i64::wrapping_add),
        Instr::I64Sub => bin_i64!(i64::wrapping_sub),
        Instr::I64Mul => bin_i64!(i64::wrapping_mul),
        Instr::I64DivS => {
            let b = pop_val(stack)?.as_i64()?;
            let a = pop_val(stack)?.as_i64()?;
            if b == 0 || (a == i64::MIN && b == -1) {
                return Err(WasmFilterError::Trap("i64.div_s trap".to_owned()));
            }
            stack.push(WasmVal::I64(a.wrapping_div(b)));
        }
        Instr::I64DivU => {
            let b = pop_val(stack)?.as_i64()? as u64;
            let a = pop_val(stack)?.as_i64()? as u64;
            if b == 0 {
                return Err(WasmFilterError::Trap("i64.div_u divide by zero".to_owned()));
            }
            stack.push(WasmVal::I64((a / b) as i64));
        }
        Instr::I64RemS => {
            let b = pop_val(stack)?.as_i64()?;
            let a = pop_val(stack)?.as_i64()?;
            if b == 0 {
                return Err(WasmFilterError::Trap("i64.rem_s divide by zero".to_owned()));
            }
            stack.push(WasmVal::I64(if a == i64::MIN && b == -1 {
                0
            } else {
                a.wrapping_rem(b)
            }));
        }
        Instr::I64RemU => {
            let b = pop_val(stack)?.as_i64()? as u64;
            let a = pop_val(stack)?.as_i64()? as u64;
            if b == 0 {
                return Err(WasmFilterError::Trap("i64.rem_u divide by zero".to_owned()));
            }
            stack.push(WasmVal::I64((a % b) as i64));
        }
        Instr::I64And => bin_i64!(|a, b| a & b),
        Instr::I64Or => bin_i64!(|a, b| a | b),
        Instr::I64Xor => bin_i64!(|a, b| a ^ b),
        Instr::I64Shl => bin_i64!(|a: i64, b: i64| a.wrapping_shl(b as u32)),
        Instr::I64ShrS => bin_i64!(|a: i64, b: i64| a.wrapping_shr(b as u32)),
        Instr::I64ShrU => bin_i64!(|a: i64, b: i64| ((a as u64).wrapping_shr(b as u32)) as i64),
        Instr::I64Rotl => bin_i64!(|a: i64, b: i64| a.rotate_left((b as u32) & 63)),
        Instr::I64Rotr => bin_i64!(|a: i64, b: i64| a.rotate_right((b as u32) & 63)),

        Instr::F32Abs => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::F32(a.abs()));
        }
        Instr::F32Neg => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::F32(-a));
        }
        Instr::F32Ceil => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::F32(a.ceil()));
        }
        Instr::F32Floor => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::F32(a.floor()));
        }
        Instr::F32Trunc => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::F32(a.trunc()));
        }
        Instr::F32Nearest => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::F32(a.round_ties_even()));
        }
        Instr::F32Sqrt => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::F32(a.sqrt()));
        }
        Instr::F32Add => bin_f32!(|a, b| a + b),
        Instr::F32Sub => bin_f32!(|a, b| a - b),
        Instr::F32Mul => bin_f32!(|a, b| a * b),
        Instr::F32Div => bin_f32!(|a, b| a / b),
        Instr::F32Min => bin_f32!(f32::min),
        Instr::F32Max => bin_f32!(f32::max),
        Instr::F32Copysign => bin_f32!(f32::copysign),

        Instr::F64Abs => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::F64(a.abs()));
        }
        Instr::F64Neg => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::F64(-a));
        }
        Instr::F64Ceil => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::F64(a.ceil()));
        }
        Instr::F64Floor => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::F64(a.floor()));
        }
        Instr::F64Trunc => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::F64(a.trunc()));
        }
        Instr::F64Nearest => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::F64(a.round_ties_even()));
        }
        Instr::F64Sqrt => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::F64(a.sqrt()));
        }
        Instr::F64Add => bin_f64!(|a, b| a + b),
        Instr::F64Sub => bin_f64!(|a, b| a - b),
        Instr::F64Mul => bin_f64!(|a, b| a * b),
        Instr::F64Div => bin_f64!(|a, b| a / b),
        Instr::F64Min => bin_f64!(f64::min),
        Instr::F64Max => bin_f64!(f64::max),
        Instr::F64Copysign => bin_f64!(f64::copysign),

        Instr::I32WrapI64 => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I32(a as i32));
        }
        Instr::I32TruncF32S => {
            let a = pop_val(stack)?.as_f32()?;
            if a.is_nan() || a < (i32::MIN as f32) || a >= 2147483648.0 {
                return Err(WasmFilterError::Trap("i32.trunc_f32_s overflow".to_owned()));
            }
            stack.push(WasmVal::I32(a as i32));
        }
        Instr::I32TruncF32U => {
            let a = pop_val(stack)?.as_f32()?;
            if a.is_nan() || a <= -1.0 || a >= 4294967296.0 {
                return Err(WasmFilterError::Trap("i32.trunc_f32_u overflow".to_owned()));
            }
            stack.push(WasmVal::I32((a as u32) as i32));
        }
        Instr::I32TruncF64S => {
            let a = pop_val(stack)?.as_f64()?;
            if a.is_nan() || a <= -2147483649.0 || a >= 2147483648.0 {
                return Err(WasmFilterError::Trap("i32.trunc_f64_s overflow".to_owned()));
            }
            stack.push(WasmVal::I32(a as i32));
        }
        Instr::I32TruncF64U => {
            let a = pop_val(stack)?.as_f64()?;
            if a.is_nan() || a <= -1.0 || a >= 4294967296.0 {
                return Err(WasmFilterError::Trap("i32.trunc_f64_u overflow".to_owned()));
            }
            stack.push(WasmVal::I32((a as u32) as i32));
        }
        Instr::I64ExtendI32S => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I64(i64::from(a)));
        }
        Instr::I64ExtendI32U => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I64(i64::from(a as u32)));
        }
        Instr::I64TruncF32S => {
            let a = pop_val(stack)?.as_f32()?;
            if a.is_nan() || a < (i64::MIN as f32) || a >= 9223372036854775808.0 {
                return Err(WasmFilterError::Trap("i64.trunc_f32_s overflow".to_owned()));
            }
            stack.push(WasmVal::I64(a as i64));
        }
        Instr::I64TruncF32U => {
            let a = pop_val(stack)?.as_f32()?;
            if a.is_nan() || a <= -1.0 || a >= 18446744073709551616.0 {
                return Err(WasmFilterError::Trap("i64.trunc_f32_u overflow".to_owned()));
            }
            stack.push(WasmVal::I64((a as u64) as i64));
        }
        Instr::I64TruncF64S => {
            let a = pop_val(stack)?.as_f64()?;
            if a.is_nan() || a < (i64::MIN as f64) || a >= 9223372036854775808.0 {
                return Err(WasmFilterError::Trap("i64.trunc_f64_s overflow".to_owned()));
            }
            stack.push(WasmVal::I64(a as i64));
        }
        Instr::I64TruncF64U => {
            let a = pop_val(stack)?.as_f64()?;
            if a.is_nan() || a <= -1.0 || a >= 18446744073709551616.0 {
                return Err(WasmFilterError::Trap("i64.trunc_f64_u overflow".to_owned()));
            }
            stack.push(WasmVal::I64((a as u64) as i64));
        }
        Instr::F32ConvertI32S => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::F32(a as f32));
        }
        Instr::F32ConvertI32U => {
            let a = pop_val(stack)?.as_i32()? as u32;
            stack.push(WasmVal::F32(a as f32));
        }
        Instr::F32ConvertI64S => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::F32(a as f32));
        }
        Instr::F32ConvertI64U => {
            let a = pop_val(stack)?.as_i64()? as u64;
            stack.push(WasmVal::F32(a as f32));
        }
        Instr::F32DemoteF64 => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::F32(a as f32));
        }
        Instr::F64ConvertI32S => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::F64(f64::from(a)));
        }
        Instr::F64ConvertI32U => {
            let a = pop_val(stack)?.as_i32()? as u32;
            stack.push(WasmVal::F64(f64::from(a)));
        }
        Instr::F64ConvertI64S => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::F64(a as f64));
        }
        Instr::F64ConvertI64U => {
            let a = pop_val(stack)?.as_i64()? as u64;
            stack.push(WasmVal::F64(a as f64));
        }
        Instr::F64PromoteF32 => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::F64(f64::from(a)));
        }
        Instr::I32ReinterpretF32 => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I32(a.to_bits() as i32));
        }
        Instr::I64ReinterpretF64 => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I64(a.to_bits() as i64));
        }
        Instr::F32ReinterpretI32 => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::F32(f32::from_bits(a as u32)));
        }
        Instr::F64ReinterpretI64 => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::F64(f64::from_bits(a as u64)));
        }
        Instr::I32Extend8S => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I32(i32::from(a as i8)));
        }
        Instr::I32Extend16S => {
            let a = pop_val(stack)?.as_i32()?;
            stack.push(WasmVal::I32(i32::from(a as i16)));
        }
        Instr::I64Extend8S => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I64(i64::from(a as i8)));
        }
        Instr::I64Extend16S => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I64(i64::from(a as i16)));
        }
        Instr::I64Extend32S => {
            let a = pop_val(stack)?.as_i64()?;
            stack.push(WasmVal::I64(i64::from(a as i32)));
        }
        Instr::I32TruncSatF32S => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I32(if a.is_nan() { 0 } else { a as i32 }));
        }
        Instr::I32TruncSatF32U => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I32(if a.is_nan() { 0 } else { (a as u32) as i32 }));
        }
        Instr::I32TruncSatF64S => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I32(if a.is_nan() { 0 } else { a as i32 }));
        }
        Instr::I32TruncSatF64U => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I32(if a.is_nan() { 0 } else { (a as u32) as i32 }));
        }
        Instr::I64TruncSatF32S => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I64(if a.is_nan() { 0 } else { a as i64 }));
        }
        Instr::I64TruncSatF32U => {
            let a = pop_val(stack)?.as_f32()?;
            stack.push(WasmVal::I64(if a.is_nan() { 0 } else { (a as u64) as i64 }));
        }
        Instr::I64TruncSatF64S => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I64(if a.is_nan() { 0 } else { a as i64 }));
        }
        Instr::I64TruncSatF64U => {
            let a = pop_val(stack)?.as_f64()?;
            stack.push(WasmVal::I64(if a.is_nan() { 0 } else { (a as u64) as i64 }));
        }
        _ => {
            return Err(WasmFilterError::Trap("unhandled instruction".to_owned()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{CanonicalMessage, ContentPart, Role};
    use serde_json::Value;
    use vibex_core::PluginId;

    fn encode_u32_leb(mut v: u32, out: &mut Vec<u8>) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn encode_i64_leb(mut v: i64, out: &mut Vec<u8>) {
        loop {
            let byte = (v & 0x7F) as u8;
            v >>= 7;
            let done = (v == 0 && (byte & 0x40) == 0) || (v == -1 && (byte & 0x40) != 0);
            if done {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
    }

    fn push_section(wasm: &mut Vec<u8>, id: u8, payload: &[u8]) {
        wasm.push(id);
        encode_u32_leb(payload.len() as u32, wasm);
        wasm.extend_from_slice(payload);
    }

    fn push_export(sec: &mut Vec<u8>, name: &str, kind: u8, idx: u32) {
        encode_u32_leb(name.len() as u32, sec);
        sec.extend_from_slice(name.as_bytes());
        sec.push(kind);
        encode_u32_leb(idx, sec);
    }

    /// Builds a real Wasm 1.0 module that embeds `decision_json` in a static
    /// data segment at address `0x1000`, exposes `vibex_alloc` (returns 0x4000),
    /// and returns `(0x1000 << 32) | decision_json.len()` from `export_name`.
    fn build_static_decision_wasm(export_name: &str, decision_json: &[u8]) -> Vec<u8> {
        let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];

        // Type section: (i32)->i32 and (i32,i32)->i64
        push_section(
            &mut wasm,
            1,
            &[2, 0x60, 1, 0x7F, 1, 0x7F, 0x60, 2, 0x7F, 0x7F, 1, 0x7E],
        );
        // Function section: fn0=type0, fn1=type1
        push_section(&mut wasm, 3, &[2, 0, 1]);
        // Memory section: 1 page min, 4 pages max
        push_section(&mut wasm, 5, &[1, 1, 1, 4]);
        // Export section
        let mut exp = vec![3];
        push_export(&mut exp, "memory", 2, 0);
        push_export(&mut exp, "vibex_alloc", 0, 0);
        push_export(&mut exp, export_name, 0, 1);
        push_section(&mut wasm, 7, &exp);

        // Code section
        let mut fn0 = vec![0x00, 0x41]; // 0 locals, i32.const 0x4000
        encode_u32_leb(0x4000, &mut fn0);
        fn0.push(0x0B);

        let packed: i64 = ((0x1000u64 << 32) | (decision_json.len() as u64)) as i64;
        let mut fn1 = vec![0x00, 0x42]; // 0 locals, i64.const packed
        encode_i64_leb(packed, &mut fn1);
        fn1.push(0x0B);

        let mut code = vec![2];
        encode_u32_leb(fn0.len() as u32, &mut code);
        code.extend_from_slice(&fn0);
        encode_u32_leb(fn1.len() as u32, &mut code);
        code.extend_from_slice(&fn1);
        push_section(&mut wasm, 10, &code);

        // Data section: active segment at offset 0x1000
        let mut data = vec![1, 0, 0x41];
        encode_u32_leb(0x1000, &mut data);
        data.push(0x0B);
        encode_u32_leb(decision_json.len() as u32, &mut data);
        data.extend_from_slice(decision_json);
        push_section(&mut wasm, 11, &data);

        wasm
    }

    /// Builds a Wasm module whose `vibex_on_request` executes an infinite loop
    /// to verify deterministic fuel metering.
    fn build_infinite_loop_wasm() -> Vec<u8> {
        let mut wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
        push_section(
            &mut wasm,
            1,
            &[2, 0x60, 1, 0x7F, 1, 0x7F, 0x60, 2, 0x7F, 0x7F, 1, 0x7E],
        );
        push_section(&mut wasm, 3, &[2, 0, 1]);
        push_section(&mut wasm, 5, &[1, 1, 1, 4]);
        let mut exp = vec![3];
        push_export(&mut exp, "memory", 2, 0);
        push_export(&mut exp, "vibex_alloc", 0, 0);
        push_export(&mut exp, "vibex_on_request", 0, 1);
        push_section(&mut wasm, 7, &exp);

        // fn0: i32.const 1024; end
        let fn0 = vec![0x00, 0x41, 0x80, 0x08, 0x0B];
        // fn1: loop empty; br 0; end; i64.const 0; end
        let fn1 = vec![0x00, 0x03, 0x40, 0x0C, 0x00, 0x0B, 0x42, 0x00, 0x0B];
        let mut code = vec![2];
        encode_u32_leb(fn0.len() as u32, &mut code);
        code.extend_from_slice(&fn0);
        encode_u32_leb(fn1.len() as u32, &mut code);
        code.extend_from_slice(&fn1);
        push_section(&mut wasm, 10, &code);
        wasm
    }

    fn make_filter(
        id: &str,
        phases: Vec<PluginGatewayFilterPhase>,
        failure_mode: PluginGatewayFilterFailureMode,
        route_groups: Vec<String>,
        wasm_bytes: Vec<u8>,
        max_fuel: u64,
    ) -> ActivePluginGatewayWasmFilter {
        ActivePluginGatewayWasmFilter {
            plugin_id: PluginId::parse("acme.guard").unwrap(),
            plugin_version: "1.0.0".to_owned(),
            filter_id: id.to_owned(),
            route_groups,
            phases,
            failure_mode,
            max_fuel,
            priority: 100,
            wasm_sha256: format!("sha-{id}"),
            wasm_bytes,
            settings: Value::Object(Default::default()),
        }
    }

    #[test]
    fn wasm_filter_chain_blocks_mutates_and_preserves_unmatched_fast_path() {
        let mut req = CanonicalRequest::for_model("group/g1/gpt-4o");
        req.messages.push(CanonicalMessage {
            role: Role::User,
            parts: vec![ContentPart::Text("my key is sk-secret".to_owned())],
        });

        let mut redacted_req = req.clone();
        redacted_req.messages[0].parts = vec![ContentPart::Text("my key is [REDACTED]".to_owned())];
        let mutate_json = serde_json::to_vec(&json!({
            "action": "mutate",
            "request": redacted_req,
        }))
        .unwrap();
        let mutate_wasm = build_static_decision_wasm("vibex_on_request", &mutate_json);

        let chain = GatewayWasmFilterChain::new();
        // Empty chain => zero-overhead fast path.
        assert!(!chain.has_filters_for(Some("g1"), PluginGatewayFilterPhase::Request));

        chain.replace_filters(vec![make_filter(
            "pii-redact",
            vec![PluginGatewayFilterPhase::Request],
            PluginGatewayFilterFailureMode::FailClosed,
            vec!["g1".to_owned()],
            mutate_wasm,
            500_000,
        )]);

        // Unmatched route group stays on zero-overhead fast path!
        assert!(!chain.has_filters_for(Some("g2"), PluginGatewayFilterPhase::Request));
        assert!(chain.has_filters_for(Some("g1"), PluginGatewayFilterPhase::Request));

        let out = chain
            .apply_request_filters(Some("g1"), WireProtocol::ChatCompletions, req)
            .expect("mutate succeeds");
        assert!(out.mutated);
        assert_eq!(
            out.request.messages[0].parts,
            vec![ContentPart::Text("my key is [REDACTED]".to_owned())]
        );

        // Blocking filter returns GatewayError::FilterBlocked without blaming upstream.
        let block_json = br#"{"action":"block","status":403,"code":"pii_blocked","message":"blocked by policy"}"#;
        let block_wasm = build_static_decision_wasm("vibex_on_request", block_json);
        chain.replace_filters(vec![make_filter(
            "blocker",
            vec![PluginGatewayFilterPhase::Request],
            PluginGatewayFilterFailureMode::FailClosed,
            vec![],
            block_wasm,
            500_000,
        )]);
        let err = chain
            .apply_request_filters(Some("g1"), WireProtocol::ChatCompletions, out.request)
            .expect_err("must block");
        assert_eq!(err.status(), 403);
        assert_eq!(err.code(), "model_gateway_filter_blocked");
        assert!(!err.blames_upstream());
        assert!(err.message().contains("blocked by policy"));
    }

    #[test]
    fn wasm_filter_enforces_fuel_metering_for_fail_closed_and_fail_open() {
        let loop_wasm = build_infinite_loop_wasm();
        let req = CanonicalRequest::for_model("group/g1/gpt-4o");

        let chain = GatewayWasmFilterChain::new();
        chain.replace_filters(vec![make_filter(
            "loop-closed",
            vec![PluginGatewayFilterPhase::Request],
            PluginGatewayFilterFailureMode::FailClosed,
            vec![],
            loop_wasm.clone(),
            2_000,
        )]);
        let err = chain
            .apply_request_filters(Some("g1"), WireProtocol::ChatCompletions, req.clone())
            .expect_err("fail-closed infinite loop must trap on fuel exhaustion");
        assert_eq!(err.status(), 502);
        assert!(
            err.message().contains("fuel budget"),
            "got: {}",
            err.message()
        );

        chain.replace_filters(vec![make_filter(
            "loop-open",
            vec![PluginGatewayFilterPhase::Request],
            PluginGatewayFilterFailureMode::FailOpen,
            vec![],
            loop_wasm,
            2_000,
        )]);
        let outcome = chain
            .apply_request_filters(Some("g1"), WireProtocol::ChatCompletions, req)
            .expect("fail-open infinite loop must forward unmodified request");
        assert!(!outcome.mutated);
    }

    #[test]
    fn wasm_filter_mutates_canonical_response_and_rejects_forbidden_imports() {
        let mut resp = CanonicalResponse {
            id: "resp_1".to_owned(),
            model: "gpt-4o".to_owned(),
            parts: vec![ContentPart::Text("hello raw".to_owned())],
            ..Default::default()
        };
        let mut scrubbed = resp.clone();
        scrubbed.parts = vec![ContentPart::Text("hello scrubbed".to_owned())];
        let mutate_json = serde_json::to_vec(&json!({
            "action": "mutate",
            "response": scrubbed,
        }))
        .unwrap();
        let wasm = build_static_decision_wasm("vibex_on_response", &mutate_json);

        let chain = GatewayWasmFilterChain::new();
        chain.replace_filters(vec![make_filter(
            "resp-scrub",
            vec![PluginGatewayFilterPhase::Response],
            PluginGatewayFilterFailureMode::FailClosed,
            vec![],
            wasm,
            500_000,
        )]);

        let out = chain
            .apply_response_filters(Some("g1"), WireProtocol::ChatCompletions, resp.clone())
            .expect("response mutate succeeds");
        assert!(out.mutated);
        assert_eq!(
            out.response.parts,
            vec![ContentPart::Text("hello scrubbed".to_owned())]
        );

        // Forbidden WASI import must be rejected at parse time!
        let mut bad_wasm = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
        push_section(&mut bad_wasm, 1, &[1, 0x60, 0, 0]);
        let mut imp = vec![1];
        let m = b"wasi_snapshot_preview1";
        let f = b"fd_read";
        encode_u32_leb(m.len() as u32, &mut imp);
        imp.extend_from_slice(m);
        encode_u32_leb(f.len() as u32, &mut imp);
        imp.extend_from_slice(f);
        imp.push(0);
        imp.push(0);
        push_section(&mut bad_wasm, 2, &imp);
        let parse_err = WasmModule::parse(&bad_wasm).expect_err("WASI import must be rejected");
        assert!(matches!(parse_err, WasmFilterError::ForbiddenImport(_)));
        resp.parts.clear();
    }
}
