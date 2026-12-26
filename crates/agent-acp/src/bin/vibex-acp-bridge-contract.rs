use std::env;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde_json::{Value, json};
use vibex_agent_acp::{
    AcpAdapterHealthReport, AcpBridgeContractAdapterReport, AcpBridgeContractRunner,
    AcpCompatibilityRegistry, BridgeContractMcpFixture, ManagedAcpAdapterStore,
    ensure_private_runtime_directory,
};
use vibex_core::unix_timestamp_ms;

const MCP_FIXTURE_MODE: &str = "--mcp-fixture-server";
const MAX_MCP_FIXTURE_LINE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ATOMIC_TEMP_ATTEMPTS: usize = 64;
static ATOMIC_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct BridgeVersionContractReport {
    schema_version: u32,
    generated_at_ms: i64,
    status: &'static str,
    managed_root: String,
    workspace_root: String,
    adapters: Vec<AdapterReport>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AdapterReport {
    agent_id: String,
    adapter_id: String,
    status: &'static str,
    health: Option<AcpAdapterHealthReport>,
    contract: Option<AcpBridgeContractAdapterReport>,
    error_code: Option<String>,
    error_category: Option<String>,
}

#[derive(Debug)]
struct Arguments {
    managed_root: PathBuf,
    workspace_root: PathBuf,
    cleanup_workspace_root: bool,
    output: Option<PathBuf>,
}

#[tokio::main]
async fn main() {
    if env::args().nth(1).as_deref() == Some(MCP_FIXTURE_MODE) {
        if let Err(error) = run_mcp_fixture_server() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }

    let result = run().await;
    if let Err(error) = result {
        eprintln!("{}: {}", error.code, error.message);
        std::process::exit(1);
    }
}

async fn run() -> vibex_core::VibexResult<()> {
    let arguments = parse_arguments()?;
    let managed_root = create_and_resolve_root(
        &arguments.managed_root,
        "acp_bridge_contract_root_create_failed",
        "acp_bridge_contract_root_resolve_failed",
        "ACP bridge contract managed root",
    )?;
    let workspace_root = create_and_resolve_root(
        &arguments.workspace_root,
        "acp_bridge_contract_workspace_create_failed",
        "acp_bridge_contract_workspace_resolve_failed",
        "ACP bridge contract workspace root",
    )?;
    let _workspace_guard = arguments
        .cleanup_workspace_root
        .then(|| DisposableWorkspaceGuard::new(workspace_root.clone()));
    let fixture_command = env::current_exe().map_err(|error| {
        vibex_core::VibexError::process(
            "acp_bridge_contract_executable_missing",
            "ACP bridge contract executable path could not be resolved",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    let store = ManagedAcpAdapterStore::new(managed_root)?;
    let registry = AcpCompatibilityRegistry::builtin()?;
    let runner = AcpBridgeContractRunner::default();

    let mut adapters = Vec::new();
    for descriptor in registry.descriptors() {
        let adapter_workspace = workspace_root.join(descriptor.adapter_id.as_str());
        ensure_private_runtime_directory(&adapter_workspace).map_err(|error| {
            vibex_core::VibexError::storage(
                "acp_bridge_contract_adapter_workspace_create_failed",
                "ACP bridge contract adapter workspace could not be created",
            )
            .with_diagnostic("error", error.code)
        })?;
        let mcp_fixture = BridgeContractMcpFixture {
            command: fixture_command.clone(),
            args: vec![MCP_FIXTURE_MODE.to_string()],
            marker_path: adapter_workspace.join("mcp-initialized.marker"),
        };
        let result = async {
            let installation = store.install(descriptor).await?;
            let health = store.health_probe(descriptor).await?;
            let contract = runner
                .run(descriptor, &installation, &adapter_workspace, &mcp_fixture)
                .await?;
            Ok::<_, vibex_core::VibexError>((health, contract))
        }
        .await;
        match result {
            Ok((health, contract)) => {
                let status = if contract.summary.gate_passed {
                    "passed"
                } else {
                    "failed"
                };
                adapters.push(AdapterReport {
                    agent_id: descriptor.agent_id.to_string(),
                    adapter_id: descriptor.adapter_id.to_string(),
                    status,
                    health: Some(health),
                    contract: Some(contract),
                    error_code: None,
                    error_category: None,
                });
            }
            Err(error) => adapters.push(AdapterReport {
                agent_id: descriptor.agent_id.to_string(),
                adapter_id: descriptor.adapter_id.to_string(),
                status: "blocked",
                health: None,
                contract: None,
                error_code: Some(error.code),
                error_category: Some(format!("{:?}", error.category).to_ascii_lowercase()),
            }),
        }
    }

    let status = if adapters.iter().all(|adapter| adapter.status == "passed") {
        "passed"
    } else if adapters.iter().any(|adapter| adapter.status == "blocked") {
        "blocked"
    } else {
        "failed"
    };
    let report = BridgeVersionContractReport {
        schema_version: 2,
        generated_at_ms: unix_timestamp_ms(),
        status,
        managed_root: "[managed-temp-root]".to_string(),
        workspace_root: "[disposable-workspace]".to_string(),
        adapters,
    };
    write_report(arguments.output, &report)?;
    if status != "passed" {
        return Err(vibex_core::VibexError::provider(
            "acp_bridge_contract_gate_failed",
            "At least one fixed ACP adapter failed the bridge version contract",
        ));
    }
    Ok(())
}

fn create_and_resolve_root(
    path: &Path,
    create_code: &str,
    resolve_code: &str,
    label: &str,
) -> vibex_core::VibexResult<PathBuf> {
    if let Some(parent) = path.parent()
        && parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name == "vibex-acp-bridge-contract")
    {
        ensure_private_runtime_directory(parent).map_err(|error| {
            vibex_core::VibexError::storage(create_code, format!("{label} could not be created"))
                .with_diagnostic("error", error.code)
        })?;
    }
    ensure_private_runtime_directory(path).map_err(|error| {
        vibex_core::VibexError::storage(create_code, format!("{label} could not be created"))
            .with_diagnostic("error", error.code)
    })?;
    path.canonicalize().map_err(|error| {
        vibex_core::VibexError::storage(resolve_code, format!("{label} could not be resolved"))
            .with_diagnostic("error", error.to_string())
    })
}

fn non_empty_absolute_env_path(raw: OsString) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    if raw.to_str().is_some_and(|text| text.trim().is_empty()) {
        return None;
    }
    let path = PathBuf::from(raw);
    path.is_absolute().then_some(path)
}

fn resolve_temp_base_dir_from(
    tmpdir_env: Option<OsString>,
    home_env: Option<OsString>,
    fallback_temp: PathBuf,
) -> PathBuf {
    if let Some(tmpdir) = tmpdir_env.and_then(non_empty_absolute_env_path) {
        return tmpdir;
    }
    if let Some(home) = home_env.and_then(non_empty_absolute_env_path) {
        return home.join("tmp");
    }
    fallback_temp
}

fn resolve_temp_base_dir() -> PathBuf {
    #[cfg(windows)]
    let home_env = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME"));
    #[cfg(not(windows))]
    let home_env = env::var_os("HOME").or_else(|| env::var_os("USERPROFILE"));

    resolve_temp_base_dir_from(env::var_os("TMPDIR"), home_env, env::temp_dir())
}

fn create_unique_private_temp(
    path: &Path,
    file_name: &str,
) -> std::io::Result<(PathBuf, fs::File)> {
    let pid = std::process::id();
    for _ in 0..MAX_ATOMIC_TEMP_ATTEMPTS {
        let seq = ATOMIC_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = path.with_file_name(format!(".{file_name}.tmp.{pid}.{seq}"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        match options.open(&candidate) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt as _;
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        drop(file);
                        let _ = fs::remove_file(&candidate);
                        return Err(error);
                    }
                }
                return Ok((candidate, file));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!(
            "failed to allocate unique temporary file for {}",
            path.display()
        ),
    ))
}

fn rename_replacing(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied
            ) && fs::symlink_metadata(to)
                .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file()) =>
        {
            fs::remove_file(to)?;
            fs::rename(from, to)
        }
        Err(error) => Err(error),
    }
}

fn write_atomic_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "output path must include a file name",
            )
        })?;
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "refusing symlink or non-regular output target",
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let (tmp_path, mut file) = create_unique_private_temp(path, &file_name)?;
    let write_result = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    if let Err(error) = rename_replacing(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    Ok(())
}

fn write_report(
    output: Option<PathBuf>,
    report: &BridgeVersionContractReport,
) -> vibex_core::VibexResult<()> {
    let bytes = serde_json::to_vec_pretty(report).map_err(|error| {
        vibex_core::VibexError::validation(
            "acp_bridge_contract_report_encode_failed",
            "ACP bridge contract report could not be encoded",
        )
        .with_diagnostic("error", error.to_string())
    })?;
    if let Some(output) = output {
        if let Some(parent) = output
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent).map_err(|error| {
                vibex_core::VibexError::storage(
                    "acp_bridge_contract_output_root_create_failed",
                    "ACP bridge contract output directory could not be created",
                )
                .with_diagnostic("error", error.to_string())
            })?;
        }
        write_atomic_private_file(&output, &bytes).map_err(|error| {
            vibex_core::VibexError::storage(
                "acp_bridge_contract_report_write_failed",
                "ACP bridge contract report could not be written",
            )
            .with_diagnostic("error", error.to_string())
        })?;
    } else {
        println!("{}", String::from_utf8_lossy(&bytes));
    }
    Ok(())
}

fn parse_arguments() -> vibex_core::VibexResult<Arguments> {
    parse_arguments_from(env::args().skip(1), resolve_temp_base_dir())
}

fn parse_arguments_from(
    mut arguments: impl Iterator<Item = String>,
    temp_base: PathBuf,
) -> vibex_core::VibexResult<Arguments> {
    let base = temp_base.join("vibex-acp-bridge-contract");
    let mut managed_root = base.join("adapters");
    let mut workspace_root = base.join(format!(
        "workspaces-{}-{}",
        std::process::id(),
        unix_timestamp_ms()
    ));
    let mut cleanup_workspace_root = true;
    let mut output = None;
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--managed-root" => {
                managed_root = required_path_argument(&mut arguments, "--managed-root")?;
            }
            "--workspace-root" => {
                workspace_root = required_path_argument(&mut arguments, "--workspace-root")?;
                cleanup_workspace_root = false;
            }
            "--output" => {
                output = Some(required_path_argument(&mut arguments, "--output")?);
            }
            _ => {
                return Err(vibex_core::VibexError::validation(
                    "acp_bridge_contract_argument_unknown",
                    "Unknown ACP bridge contract argument",
                )
                .with_diagnostic("argument", argument));
            }
        }
    }
    if !managed_root.is_absolute() || !workspace_root.is_absolute() {
        return Err(vibex_core::VibexError::validation(
            "acp_bridge_contract_root_relative",
            "ACP bridge contract managed and workspace roots must be absolute",
        ));
    }
    Ok(Arguments {
        managed_root,
        workspace_root,
        cleanup_workspace_root,
        output,
    })
}

struct DisposableWorkspaceGuard {
    path: PathBuf,
}

impl DisposableWorkspaceGuard {
    fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl Drop for DisposableWorkspaceGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn required_path_argument(
    arguments: &mut impl Iterator<Item = String>,
    name: &str,
) -> vibex_core::VibexResult<PathBuf> {
    arguments.next().map(PathBuf::from).ok_or_else(|| {
        vibex_core::VibexError::validation(
            "acp_bridge_contract_argument_missing",
            format!("{name} requires a path"),
        )
    })
}

fn read_bounded_stdin_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<bool, String> {
    buf.clear();
    let mut saw_any = false;
    let mut oversized = false;
    let limit = max_bytes.saturating_add(2);
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.to_string()),
        };
        if chunk.is_empty() {
            if !saw_any {
                return Ok(false);
            }
            if oversized {
                return Err(format!(
                    "MCP fixture stdin line exceeds {max_bytes}-byte limit"
                ));
            }
            break;
        }
        saw_any = true;
        let (consume_len, found_newline) = match chunk.iter().position(|&byte| byte == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (chunk.len(), false),
        };
        if !oversized {
            if buf.len().saturating_add(consume_len) > limit {
                oversized = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&chunk[..consume_len]);
            }
        }
        reader.consume(consume_len);
        if found_newline {
            if oversized {
                return Err(format!(
                    "MCP fixture stdin line exceeds {max_bytes}-byte limit"
                ));
            }
            break;
        }
    }
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    if buf.len() > max_bytes {
        buf.clear();
        return Err(format!(
            "MCP fixture stdin line exceeds {max_bytes}-byte limit"
        ));
    }
    Ok(true)
}

fn run_mcp_fixture_server() -> Result<(), String> {
    let marker = env::var_os("VIBEX_ACP_CONTRACT_MCP_MARKER")
        .map(PathBuf::from)
        .ok_or_else(|| "MCP fixture marker path is missing".to_string())?;
    let stdin = std::io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut stdout = std::io::stdout().lock();
    run_mcp_fixture_server_io(&mut reader, &mut stdout, &marker)
}

fn run_mcp_fixture_server_io<R: BufRead, W: Write>(
    reader: &mut R,
    stdout: &mut W,
    marker: &Path,
) -> Result<(), String> {
    let mut line_buf = Vec::new();
    while read_bounded_stdin_line(reader, &mut line_buf, MAX_MCP_FIXTURE_LINE_BYTES)? {
        let line = std::str::from_utf8(&line_buf).map_err(|error| error.to_string())?;
        let request: Value = serde_json::from_str(line).map_err(|error| error.to_string())?;
        let Some(id) = request.get("id").cloned() else {
            continue;
        };
        let method = request.get("method").and_then(Value::as_str);
        let result = match method {
            Some("initialize") => {
                if let Some(parent) = marker
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty())
                {
                    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                write_atomic_private_file(marker, b"initialized\n")
                    .map_err(|error| error.to_string())?;
                let requested_version = request
                    .get("params")
                    .and_then(|params| params.get("protocolVersion"))
                    .cloned()
                    .unwrap_or_else(|| Value::String("2025-06-18".to_string()));
                json!({
                    "protocolVersion": requested_version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "vibex-contract-fixture", "version": "1.0.0" }
                })
            }
            Some("tools/list") => json!({
                "tools": [{
                    "name": "contract_marker",
                    "description": "Returns a deterministic contract marker",
                    "inputSchema": { "type": "object", "properties": {} }
                }]
            }),
            Some("tools/call") => json!({
                "content": [{ "type": "text", "text": "contract-marker" }],
                "isError": false
            }),
            Some("resources/list") => json!({ "resources": [] }),
            Some("prompts/list") => json!({ "prompts": [] }),
            Some("ping") => json!({}),
            _ => {
                let response = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": "fixture method unavailable" }
                });
                writeln!(stdout, "{response}").map_err(|error| error.to_string())?;
                stdout.flush().map_err(|error| error.to_string())?;
                continue;
            }
        };
        let response = json!({ "jsonrpc": "2.0", "id": id, "result": result });
        writeln!(stdout, "{response}").map_err(|error| error.to_string())?;
        stdout.flush().map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use tempfile::TempDir;

    fn sample_report() -> BridgeVersionContractReport {
        BridgeVersionContractReport {
            schema_version: 2,
            generated_at_ms: 1_700_000_000_000,
            status: "passed",
            managed_root: "[managed-temp-root]".to_string(),
            workspace_root: "[disposable-workspace]".to_string(),
            adapters: Vec::new(),
        }
    }

    #[test]
    fn temp_base_dir_prefers_tmpdir_then_home_tmp_then_fallback() {
        let abs = |rel: &str| {
            if cfg!(windows) {
                PathBuf::from(format!(r"C:\{}", rel.replace('/', "\\")))
            } else {
                PathBuf::from(format!("/{rel}"))
            }
        };
        let fallback = abs("fallback/tmp");
        let custom_tmp = abs("custom/tmp");
        let home_user = abs("home/user");
        let home_tmp = home_user.join("tmp");

        assert_eq!(
            resolve_temp_base_dir_from(
                Some(custom_tmp.as_os_str().to_os_string()),
                Some(home_user.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            custom_tmp
        );
        assert_eq!(
            resolve_temp_base_dir_from(
                Some(OsString::from("   ")),
                Some(home_user.as_os_str().to_os_string()),
                fallback.clone(),
            ),
            home_tmp
        );
        assert_eq!(
            resolve_temp_base_dir_from(None, None, fallback.clone()),
            fallback
        );

        let args = parse_arguments_from(std::iter::empty(), home_tmp.clone())
            .expect("parse default arguments");
        let contract_root = home_tmp.join("vibex-acp-bridge-contract");
        assert_eq!(args.managed_root, contract_root.join("adapters"));
        assert_eq!(args.workspace_root.parent(), Some(contract_root.as_path()));
        assert!(
            args.workspace_root
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("workspaces-"))
        );
    }

    #[test]
    fn create_and_resolve_root_enforces_0700_and_report_writes_0600_atomically() {
        let temp = TempDir::new().unwrap();
        let root = temp
            .path()
            .join("vibex-acp-bridge-contract")
            .join("adapters");
        let resolved = create_and_resolve_root(&root, "create", "resolve", "root").unwrap();
        assert!(resolved.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&resolved).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                fs::metadata(resolved.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }

        let report_path = temp.path().join("nested").join("report.json");
        write_report(Some(report_path.clone()), &sample_report()).unwrap();
        let parsed: Value = serde_json::from_slice(&fs::read(&report_path).unwrap()).unwrap();
        assert_eq!(parsed["status"], "passed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};
            assert_eq!(
                fs::metadata(&report_path).unwrap().permissions().mode() & 0o777,
                0o600
            );

            let victim = temp.path().join("victim.json");
            fs::write(&victim, b"untouched").unwrap();
            let link = temp.path().join("link-report.json");
            symlink(&victim, &link).unwrap();
            let err = write_report(Some(link), &sample_report()).unwrap_err();
            assert_eq!(err.code, "acp_bridge_contract_report_write_failed");
            assert_eq!(fs::read(&victim).unwrap(), b"untouched");
        }
    }

    #[test]
    #[ignore = "invoked in isolated subprocess to test bare-relative --output"]
    fn write_report_bare_relative_helper() {
        if env::var_os("VIBEX_BRIDGE_CONTRACT_BARE_RELATIVE").is_none() {
            return;
        }
        let path = PathBuf::from("report.json");
        assert_eq!(path.parent(), Some(Path::new("")));
        write_report(Some(path), &sample_report()).expect("bare relative write_report");
    }

    #[test]
    fn write_report_supports_bare_relative_output_path() {
        let dir = TempDir::new().unwrap();
        let output = std::process::Command::new(env::current_exe().unwrap())
            .current_dir(dir.path())
            .args([
                "--exact",
                "tests::write_report_bare_relative_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VIBEX_BRIDGE_CONTRACT_BARE_RELATIVE", "1")
            .output()
            .expect("run bare relative report helper");
        assert!(
            output.status.success(),
            "bare relative helper failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let written = dir.path().join("report.json");
        let parsed: Value = serde_json::from_slice(&fs::read(&written).unwrap()).unwrap();
        assert_eq!(parsed["status"], "passed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(&written).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn mcp_fixture_server_bounds_stdin_and_writes_0600_atomic_marker() {
        let dir = TempDir::new().unwrap();
        let marker = dir.path().join("mcp-initialized.marker");
        let input = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\"}}\n";
        let mut reader = BufReader::new(std::io::Cursor::new(&input[..]));
        let mut output = Vec::new();
        run_mcp_fixture_server_io(&mut reader, &mut output, &marker).unwrap();
        assert_eq!(fs::read(&marker).unwrap(), b"initialized\n");
        let resp: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(resp["id"], 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{PermissionsExt as _, symlink};
            assert_eq!(
                fs::metadata(&marker).unwrap().permissions().mode() & 0o777,
                0o600
            );

            let victim = dir.path().join("marker-victim");
            fs::write(&victim, b"untouched").unwrap();
            let symlink_marker = dir.path().join("symlink-marker");
            symlink(&victim, &symlink_marker).unwrap();
            let mut reader = BufReader::new(std::io::Cursor::new(&input[..]));
            let mut out = Vec::new();
            assert!(run_mcp_fixture_server_io(&mut reader, &mut out, &symlink_marker).is_err());
            assert_eq!(fs::read(&victim).unwrap(), b"untouched");
        }

        // Oversized (>4 MiB) stdin line is rejected without unbounded buffering.
        let oversized = std::io::repeat(b'x')
            .take((MAX_MCP_FIXTURE_LINE_BYTES + 1024) as u64)
            .chain(&b"\n"[..]);
        let mut oversized_reader = BufReader::new(oversized);
        let mut out = Vec::new();
        let err = run_mcp_fixture_server_io(&mut oversized_reader, &mut out, &marker).unwrap_err();
        assert!(err.contains("exceeds"));
    }
}
