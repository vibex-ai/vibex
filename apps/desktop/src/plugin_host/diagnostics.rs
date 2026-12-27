//! Per-plugin bounded redacted diagnostics ring buffer, HostChannel RPC trace
//! timeline, warm background worker telemetry, and runtime metrics.
//!
//! Collects VM error-boundary events (with SourceMap v3 remapping), HostChannel
//! RPC call traces, denied RPC calls, warm worker hit/miss stats, resource-limit
//! terminations, and dev-watcher reload events so Config Center's `Diagnostics`
//! tab can display live runtime health without leaking secrets.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use regex::Regex;
use vibex_core::{PluginId, unix_timestamp_ms};

const MAX_DIAGNOSTIC_ENTRIES_PER_PLUGIN: usize = 200;
const MAX_RPC_TRACES_PER_PLUGIN: usize = 64;
const MAX_MESSAGE_CHARS: usize = 600;
const MAX_TRACE_SUMMARY_CHARS: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginDiagnosticLevel {
    Info,
    Warn,
    Error,
    RpcDenied,
    ResourceLimit,
}

impl PluginDiagnosticLevel {
    pub fn tag(self) -> &'static str {
        match self {
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
            Self::RpcDenied => "RPC_DENIED",
            Self::ResourceLimit => "LIMIT",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginDiagnosticEntry {
    pub timestamp_ms: i64,
    pub level: PluginDiagnosticLevel,
    pub source: String,
    pub code: String,
    pub message: String,
}

/// One redacted HostChannel RPC invocation trace for the Diagnostics timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRpcTraceEntry {
    pub timestamp_ms: i64,
    pub method: String,
    /// `"ok"`, `"denied"`, or `"error"`.
    pub status: String,
    pub duration_ms: u64,
    pub summary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginRuntimeMetrics {
    pub active_mounts: usize,
    pub total_mounts: u64,
    pub rpc_allowed_count: u64,
    pub rpc_denied_count: u64,
    pub error_count: u64,
    pub reload_count: u64,
    pub last_reload_ms: Option<i64>,
    pub last_error: Option<String>,
    pub warm_worker_active: bool,
    pub warm_worker_hits: u64,
    pub warm_worker_misses: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginDiagnosticsSnapshot {
    pub metrics: PluginRuntimeMetrics,
    pub entries: Vec<PluginDiagnosticEntry>,
    pub rpc_traces: Vec<PluginRpcTraceEntry>,
}

#[derive(Default)]
struct PerPluginDiagnostics {
    metrics: PluginRuntimeMetrics,
    entries: VecDeque<PluginDiagnosticEntry>,
    rpc_traces: VecDeque<PluginRpcTraceEntry>,
}

/// Thread-safe diagnostics store shared between `PluginHost`, `HostChannel`
/// handlers, `PluginViewMount` error boundaries, warm background workers, and
/// Config Center.
#[derive(Clone, Default)]
pub struct PluginDiagnosticsRegistry {
    inner: Arc<Mutex<BTreeMap<String, PerPluginDiagnostics>>>,
}

impl PluginDiagnosticsRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(
        &self,
        plugin_id: &PluginId,
        level: PluginDiagnosticLevel,
        source: impl Into<String>,
        code: impl Into<String>,
        message: impl AsRef<str>,
    ) {
        let redacted = truncate_chars(&redact_diagnostic_text(message.as_ref()), MAX_MESSAGE_CHARS);
        let entry = PluginDiagnosticEntry {
            timestamp_ms: unix_timestamp_ms(),
            level,
            source: source.into(),
            code: code.into(),
            message: redacted.clone(),
        };
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.entry(plugin_id.as_str().to_owned()).or_default();
        match level {
            PluginDiagnosticLevel::Error | PluginDiagnosticLevel::ResourceLimit => {
                state.metrics.error_count = state.metrics.error_count.saturating_add(1);
                state.metrics.last_error = Some(redacted);
            }
            PluginDiagnosticLevel::RpcDenied => {
                state.metrics.rpc_denied_count = state.metrics.rpc_denied_count.saturating_add(1);
            }
            PluginDiagnosticLevel::Info | PluginDiagnosticLevel::Warn => {}
        }
        if state.entries.len() >= MAX_DIAGNOSTIC_ENTRIES_PER_PLUGIN {
            state.entries.pop_front();
        }
        state.entries.push_back(entry);
    }

    pub fn record_rpc_allowed(&self, plugin_id: &PluginId) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.entry(plugin_id.as_str().to_owned()).or_default();
        state.metrics.rpc_allowed_count = state.metrics.rpc_allowed_count.saturating_add(1);
    }

    /// Appends a bounded redacted HostChannel RPC trace entry for the live
    /// Diagnostics RPC timeline.
    pub fn record_rpc_trace(
        &self,
        plugin_id: &PluginId,
        method: impl Into<String>,
        status: impl Into<String>,
        duration_ms: u64,
        summary: impl AsRef<str>,
    ) {
        let redacted = truncate_chars(
            &redact_diagnostic_text(summary.as_ref()),
            MAX_TRACE_SUMMARY_CHARS,
        );
        let trace = PluginRpcTraceEntry {
            timestamp_ms: unix_timestamp_ms(),
            method: method.into(),
            status: status.into(),
            duration_ms,
            summary: redacted,
        };
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.entry(plugin_id.as_str().to_owned()).or_default();
        if state.rpc_traces.len() >= MAX_RPC_TRACES_PER_PLUGIN {
            state.rpc_traces.pop_front();
        }
        state.rpc_traces.push_back(trace);
    }

    pub fn record_warm_worker_hit(&self, plugin_id: &PluginId) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.entry(plugin_id.as_str().to_owned()).or_default();
        state.metrics.warm_worker_hits = state.metrics.warm_worker_hits.saturating_add(1);
        state.metrics.warm_worker_active = true;
    }

    pub fn record_warm_worker_miss(&self, plugin_id: &PluginId) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.entry(plugin_id.as_str().to_owned()).or_default();
        state.metrics.warm_worker_misses = state.metrics.warm_worker_misses.saturating_add(1);
        state.metrics.warm_worker_active = true;
    }

    pub fn set_warm_worker_active(&self, plugin_id: &PluginId, active: bool) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(state) = guard.get_mut(plugin_id.as_str()) {
            state.metrics.warm_worker_active = active;
        }
    }

    pub fn record_mount(&self, plugin_id: &PluginId, slot: &str, view_id: &str) {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let state = guard.entry(plugin_id.as_str().to_owned()).or_default();
            state.metrics.active_mounts = state.metrics.active_mounts.saturating_add(1);
            state.metrics.total_mounts = state.metrics.total_mounts.saturating_add(1);
        }
        self.record(
            plugin_id,
            PluginDiagnosticLevel::Info,
            "mount",
            "plugin_view_mounted",
            format!("Mounted view `{view_id}` in slot `{slot}`"),
        );
    }

    pub fn record_unmount(&self, plugin_id: &PluginId, view_id: &str) {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(state) = guard.get_mut(plugin_id.as_str()) {
                state.metrics.active_mounts = state.metrics.active_mounts.saturating_sub(1);
            }
        }
        self.record(
            plugin_id,
            PluginDiagnosticLevel::Info,
            "mount",
            "plugin_view_unmounted",
            format!("Unmounted view `{view_id}`"),
        );
    }

    pub fn record_reload(&self, plugin_id: &PluginId, reason: &str) {
        let now = unix_timestamp_ms();
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let state = guard.entry(plugin_id.as_str().to_owned()).or_default();
            state.metrics.reload_count = state.metrics.reload_count.saturating_add(1);
            state.metrics.last_reload_ms = Some(now);
        }
        self.record(
            plugin_id,
            PluginDiagnosticLevel::Info,
            "watcher",
            "plugin_hot_reloaded",
            reason,
        );
    }

    pub fn snapshot(&self, plugin_id: &PluginId) -> PluginDiagnosticsSnapshot {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get(plugin_id.as_str())
            .map(|state| PluginDiagnosticsSnapshot {
                metrics: state.metrics.clone(),
                entries: state.entries.iter().cloned().collect(),
                rpc_traces: state.rpc_traces.iter().cloned().collect(),
            })
            .unwrap_or_default()
    }

    pub fn clear(&self, plugin_id: &PluginId) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(plugin_id.as_str());
    }
}

/// Redacts common API keys, bearer tokens, and URL credentials from plugin
/// diagnostics before storing or showing them in the UI.
pub fn redact_diagnostic_text(raw: &str) -> String {
    use std::sync::OnceLock;
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        vec![
            (
                Regex::new(r"(?i)(bearer\s+)[A-Za-z0-9._~+/=-]{8,}").expect("bearer regex"),
                "${1}[REDACTED]",
            ),
            (
                Regex::new(r"\b(sk-[A-Za-z0-9_-]{12,}|ghp_[A-Za-z0-9]{16,}|gho_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{16,}|xox[baprs]-[A-Za-z0-9-]{12,}|AIza[0-9A-Za-z_-]{20,})\b")
                    .expect("token regex"),
                "[REDACTED]",
            ),
            (
                Regex::new(r"(https?://)([^/\s:@]+):([^/\s@]+)@").expect("url cred regex"),
                "${1}[REDACTED]:[REDACTED]@",
            ),
        ]
    });
    let mut out = raw.to_owned();
    for (re, replacement) in patterns {
        out = re.replace_all(&out, *replacement).into_owned();
    }
    out
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
}
