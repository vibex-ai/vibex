//! Automated headless QuickJS `nsh_engine` sandbox containment, capability
//! intersection, path confinement, outbound URL phishing guard, and dev
//! watcher re-approval tests.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use nsh_core::{ApproxTextEngine, MountBatch, Size, geometry::px};
use nsh_engine::{AppError, AppErrorKind, Engine, EngineConfig, HostChannel, Limits, MountSink};
use serde_json::{Value, json};
use vibex_core::{
    PLUGIN_MANIFEST_SCHEMA_VERSION, PluginCapabilities, PluginCategory, PluginContributes,
    PluginId, PluginManifest, PluginSlotKind, PluginSourceKind, PluginViewContribution,
    WorkspaceId,
};

use super::diagnostics::{
    PluginDiagnosticLevel, PluginDiagnosticsRegistry, redact_diagnostic_text,
};
use super::router::{
    PluginHostContext, PluginKvStore, PluginSharedRuntimeState, PluginWorkspaceSnapshot,
    attach_vibex_host_channel,
};
use super::sandbox::{
    EffectivePluginGrants, HostPolicyCeiling, build_sandboxed_bundle, inspect_plugin_outbound_url,
    plugin_sandbox_limits, resolve_confined_workspace_path,
};
use super::view::is_fatal_plugin_error;
use super::watcher::{PluginDevWatchEvent, evaluate_local_plugin_change};

struct TestReportSink {
    errors: Mutex<mpsc::Sender<AppError>>,
}

impl MountSink for TestReportSink {
    fn submit(&self, _batch: MountBatch) {}

    fn report(&self, error: &AppError) {
        let _ = self.errors.lock().unwrap().send(error.clone());
    }
}

fn sandbox_tempdir(prefix: &str) -> tempfile::TempDir {
    let base = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("tmp"))
        .filter(|p| p.is_dir() || fs::create_dir_all(p).is_ok())
        .unwrap_or_else(std::env::temp_dir);
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(base)
        .expect("sandbox tempdir")
}

fn sample_manifest(capabilities: PluginCapabilities) -> PluginManifest {
    PluginManifest {
        schema_version: PLUGIN_MANIFEST_SCHEMA_VERSION.to_owned(),
        api_version: Some("1".to_owned()),
        id: PluginId::parse("acme.sandbox-test").expect("valid id"),
        slug: "sandbox-test".to_owned(),
        name: "Sandbox Test".to_owned(),
        name_locales: BTreeMap::new(),
        version: "1.0.0".to_owned(),
        min_vibex_version: "0.2.0".to_owned(),
        nsh_runtime_version: Some("0.11.0".to_owned()),
        publisher: "acme".to_owned(),
        license: "MIT".to_owned(),
        description: "Sandbox test plugin".to_owned(),
        description_locales: BTreeMap::new(),
        readme_locales: BTreeMap::new(),
        screenshots: Vec::new(),
        category: PluginCategory::NativeUi,
        tags: vec![],
        icon: None,
        icon_light: None,
        icon_dark: None,
        homepage: None,
        repository: None,
        contributes: PluginContributes {
            views: vec![PluginViewContribution {
                id: "panel".to_owned(),
                title: "Panel".to_owned(),
                slot: PluginSlotKind::RightRail,
                entry: "ui/bundle.js".to_owned(),
                icon: None,
                icon_light: None,
                icon_dark: None,
                supports_compact_mobile: false,
            }],
            ..Default::default()
        },
        capabilities,
    }
}

fn run_headless_js(
    bundle: nsh_engine::Bundle,
    limits: Limits,
    host: HostChannel,
) -> (Engine, mpsc::Receiver<AppError>) {
    let (tx, rx) = mpsc::channel();
    let config = EngineConfig {
        viewport: Size::new(px(400.0), px(300.0)),
        limits,
        host,
        ..EngineConfig::new(bundle)
    };
    let engine = Engine::start(
        config,
        || ApproxTextEngine,
        TestReportSink {
            errors: Mutex::new(tx),
        },
    )
    .expect("start headless nsh_engine");
    (engine, rx)
}

#[test]
fn default_sandbox_limits_match_spec_constants() {
    let limits = plugin_sandbox_limits();
    assert_eq!(limits.memory_bytes, 64 * 1024 * 1024);
    assert_eq!(limits.stack_bytes, 2 * 1024 * 1024);
    assert_eq!(limits.load_budget, Duration::from_millis(2_000));
    assert_eq!(limits.call_budget, Duration::from_millis(250));
    assert_eq!(limits.max_nodes, 4_000);
    assert_eq!(limits.max_op_values, 32_768);
    assert_eq!(limits.max_canvas_ops, 16_384);
}

#[test]
fn quickjs_oom_containment_stops_vm_without_crashing_host() {
    let manifest = sample_manifest(PluginCapabilities::default());
    let grants = EffectivePluginGrants::compute(
        &manifest,
        &BTreeMap::new(),
        PluginSourceKind::Marketplace,
        &HostPolicyCeiling::default(),
    );
    let oom_js = br#"
        const chunks = [];
        for (let i = 0; i < 10000; i++) {
            chunks.push(new Uint8Array(1024 * 1024));
        }
    "#;
    let bundle = build_sandboxed_bundle(&manifest.id, "ui/bundle.js", oom_js, &grants, true)
        .expect("bundle");

    let mut tight_limits = plugin_sandbox_limits();
    tight_limits.memory_bytes = 4 * 1024 * 1024;

    let (_engine, errors) = run_headless_js(bundle, tight_limits, HostChannel::new());
    let err = errors
        .recv_timeout(Duration::from_secs(5))
        .expect("OOM must emit a fatal AppError");
    assert!(
        is_fatal_plugin_error(&err),
        "expected fatal OOM error, got {:?}: {}",
        err.kind,
        err.message
    );
    assert!(
        err.message.to_ascii_lowercase().contains("out of memory"),
        "expected out-of-memory diagnostic, got: {}",
        err.message
    );
}

#[test]
fn quickjs_infinite_loop_timeout_aborts_runaway_script() {
    let manifest = sample_manifest(PluginCapabilities::default());
    let grants = EffectivePluginGrants::compute(
        &manifest,
        &BTreeMap::new(),
        PluginSourceKind::Marketplace,
        &HostPolicyCeiling::default(),
    );
    let loop_js = b"while (true) {}";
    let bundle = build_sandboxed_bundle(&manifest.id, "ui/bundle.js", loop_js, &grants, true)
        .expect("bundle");

    let mut tight_limits = plugin_sandbox_limits();
    tight_limits.load_budget = Duration::from_millis(120);
    tight_limits.call_budget = Duration::from_millis(100);

    let (_engine, errors) = run_headless_js(bundle, tight_limits, HostChannel::new());
    let err = errors
        .recv_timeout(Duration::from_secs(5))
        .expect("infinite loop must trigger budget timeout error");
    assert!(
        matches!(err.kind, AppErrorKind::Load | AppErrorKind::Stopped),
        "expected Load/Stopped timeout error, got {:?}: {}",
        err.kind,
        err.message
    );
}

#[test]
fn unauthorized_host_rpc_denied_and_authorized_storage_rpc_succeeds() {
    let manifest = sample_manifest(PluginCapabilities {
        storage: true,
        workspace: vec!["read".to_owned(), "write".to_owned()],
        ..Default::default()
    });
    // User approves ONLY `storage`, NOT `workspace.write`!
    let mut approved = BTreeMap::new();
    approved.insert("storage".to_owned(), true);
    approved.insert("workspace.write".to_owned(), false);

    let grants = EffectivePluginGrants::compute(
        &manifest,
        &approved,
        PluginSourceKind::Marketplace,
        &HostPolicyCeiling::default(),
    );
    assert!(grants.has_rpc("vibex.storage.kv.set"));
    assert!(!grants.has_rpc("vibex.workspace.writeFile"));

    let kv = Arc::new(PluginKvStore::in_memory());
    let diagnostics = PluginDiagnosticsRegistry::new();
    let shared = Arc::new(PluginSharedRuntimeState::default());

    let host = HostChannel::new();
    let ctx = Arc::new(PluginHostContext::new(
        manifest.id.clone(),
        manifest.version.clone(),
        PluginSlotKind::RightRail,
        "panel".to_owned(),
        manifest.clone(),
        grants.clone(),
        shared,
        None,
        None,
        kv.clone(),
        diagnostics.clone(),
        None,
    ));
    attach_vibex_host_channel(&host, ctx);

    // JS calls an authorized storage RPC AND attempts an unauthorized writeFile RPC.
    let js = br#"
        import { host } from "nsh";
        (async () => {
            await host.call("vibex.storage.kv.set", { key: "greeting", value: "hello-sandbox" });
            const got = await host.call("vibex.storage.kv.get", { key: "greeting" });
            let denied = false;
            try {
                await host.call("vibex.workspace.writeFile", { path: "pwn.txt", content: "bad" });
            } catch (_err) {
                denied = true;
            }
            await host.call("vibex.storage.kv.set", {
                key: "probe",
                value: { got, denied }
            });
        })();
    "#;
    let bundle =
        build_sandboxed_bundle(&manifest.id, "ui/bundle.js", js, &grants, true).expect("bundle");

    let (_engine, errors) = run_headless_js(bundle, plugin_sandbox_limits(), host);

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut probe = None;
    while std::time::Instant::now() < deadline {
        if let Some(val) = kv.get("probe") {
            probe = Some(val);
            break;
        }
        if let Ok(err) = errors.try_recv() {
            panic!("unexpected JS error during RPC test: {err}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let probe = probe.expect("authorized storage RPC should complete inside QuickJS");
    assert_eq!(probe, json!({ "got": "hello-sandbox", "denied": true }));
    assert!(diagnostics.snapshot(&manifest.id).metrics.rpc_allowed_count >= 3);
}

#[test]
fn workspace_path_confinement_rejects_traversal_and_symlink_escapes() {
    let dir = sandbox_tempdir("vibex-ws-confine-");
    let ws_root = dir.path().join("workspace");
    let outside = dir.path().join("outside.txt");
    fs::create_dir_all(ws_root.join("src")).expect("ws src");
    fs::write(ws_root.join("src/ok.txt"), "inside-workspace").expect("write ok");
    fs::write(&outside, "secret-outside").expect("write outside");

    // 1. Direct path confinement checks
    let ok_path = resolve_confined_workspace_path(&ws_root, "src/ok.txt").expect("confined");
    assert!(ok_path.ends_with("src/ok.txt"));
    assert!(resolve_confined_workspace_path(&ws_root, "../outside.txt").is_err());
    assert!(resolve_confined_workspace_path(&ws_root, "/etc/passwd").is_err());
    assert!(resolve_confined_workspace_path(&ws_root, "src/../../outside.txt").is_err());

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, ws_root.join("src/link.txt")).expect("symlink");
        assert!(
            resolve_confined_workspace_path(&ws_root, "src/link.txt").is_err(),
            "symlinks must be rejected"
        );
    }

    // 2. End-to-end QuickJS HostChannel readFile traversal denial vs valid read
    let manifest = sample_manifest(PluginCapabilities {
        workspace: vec!["read".to_owned()],
        storage: true,
        ..Default::default()
    });
    let mut approved = BTreeMap::new();
    approved.insert("workspace.read".to_owned(), true);
    approved.insert("storage".to_owned(), true);
    let grants = EffectivePluginGrants::compute(
        &manifest,
        &approved,
        PluginSourceKind::Marketplace,
        &HostPolicyCeiling::default(),
    );

    let shared = Arc::new(PluginSharedRuntimeState::default());
    shared.set_active_workspace(Some(PluginWorkspaceSnapshot {
        workspace_id: WorkspaceId::new(),
        project_name: "Test".to_owned(),
        root_path: ws_root.clone(),
    }));
    let kv = Arc::new(PluginKvStore::in_memory());
    let diagnostics = PluginDiagnosticsRegistry::new();
    let host = HostChannel::new();
    attach_vibex_host_channel(
        &host,
        Arc::new(PluginHostContext::new(
            manifest.id.clone(),
            manifest.version.clone(),
            PluginSlotKind::RightRail,
            "panel".to_owned(),
            manifest.clone(),
            grants.clone(),
            shared,
            None,
            None,
            kv.clone(),
            diagnostics.clone(),
            None,
        )),
    );

    let js = br#"
        import { host } from "nsh";
        (async () => {
            const ok = await host.call("vibex.workspace.readFile", { path: "src/ok.txt" });
            let escapedDenied = false;
            try {
                await host.call("vibex.workspace.readFile", { path: "../outside.txt" });
            } catch (_err) {
                escapedDenied = true;
            }
            await host.call("vibex.storage.kv.set", {
                key: "fs_probe",
                value: { content: ok.content, escapedDenied }
            });
        })();
    "#;
    let bundle =
        build_sandboxed_bundle(&manifest.id, "ui/bundle.js", js, &grants, true).expect("bundle");
    let (_engine, errors) = run_headless_js(bundle, plugin_sandbox_limits(), host);

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut res = None;
    while std::time::Instant::now() < deadline {
        if let Some(val) = kv.get("fs_probe") {
            res = Some(val);
            break;
        }
        if let Ok(err) = errors.try_recv() {
            panic!("unexpected JS error during path confinement test: {err}");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert_eq!(
        res,
        Some(json!({ "content": "inside-workspace", "escapedDenied": true }))
    );
    let snap = diagnostics.snapshot(&manifest.id);
    assert!(
        snap.entries
            .iter()
            .any(|e| e.level == PluginDiagnosticLevel::RpcDenied)
    );
}

#[test]
fn unsigned_nshc_bytecode_is_refused_and_url_phishing_guard_enforces_hosts() {
    let manifest = sample_manifest(PluginCapabilities::default());
    let grants = EffectivePluginGrants::compute(
        &manifest,
        &BTreeMap::new(),
        PluginSourceKind::Marketplace,
        &HostPolicyCeiling::default(),
    );
    let err = build_sandboxed_bundle(&manifest.id, "ui/bundle.nshc", b"\x02\x00", &grants, true)
        .expect_err("unsigned .nshc must be refused");
    assert_eq!(err.code, "plugin_integrity_failed");

    let schemes = vec!["https".to_owned()];
    assert!(inspect_plugin_outbound_url("https://user:pass@example.com", &schemes).is_err());
    assert!(inspect_plugin_outbound_url("javascript:alert(1)", &schemes).is_err());
    assert!(inspect_plugin_outbound_url("file:///etc/passwd", &schemes).is_err());
    let idn = inspect_plugin_outbound_url("https://münchen.example/docs", &schemes)
        .expect("valid https IDN");
    assert_eq!(idn.ascii_host, "xn--mnchen-3ya.example");

    let redacted = redact_diagnostic_text(
        "Authorization: Bearer supersecrettoken12345 failed with sk-abcdef1234567890",
    );
    assert!(!redacted.contains("supersecrettoken12345"));
    assert!(!redacted.contains("sk-abcdef1234567890"));
}

#[test]
fn dev_watcher_gates_permission_expansion_behind_pending_approval() {
    let dir = sandbox_tempdir("vibex-dev-watch-");
    let plugin_dir = dir.path().join("local-plugin");
    fs::create_dir_all(plugin_dir.join("ui")).expect("ui dir");
    fs::write(plugin_dir.join("ui/bundle.js"), "console.log('v1');\n").expect("write js");

    let manifest_v1 = sample_manifest(PluginCapabilities {
        storage: true,
        ..Default::default()
    });
    fs::write(
        plugin_dir.join("vibex-plugin.json"),
        serde_json::to_string_pretty(&manifest_v1).expect("json"),
    )
    .expect("write manifest v1");

    // 1. Safe UI code edit with identical permissions triggers HotReload
    let first = evaluate_local_plugin_change(&manifest_v1.id, &plugin_dir, &manifest_v1, "", "")
        .expect("initial digest change");
    assert!(matches!(first.0, PluginDevWatchEvent::HotReload { .. }));
    let (_, digest1, theme1) = first;

    fs::write(plugin_dir.join("ui/bundle.js"), "console.log('v2');\n").expect("update js");
    let second = evaluate_local_plugin_change(
        &manifest_v1.id,
        &plugin_dir,
        &manifest_v1,
        &digest1,
        &theme1,
    )
    .expect("code edit must trigger reload");
    assert!(matches!(second.0, PluginDevWatchEvent::HotReload { .. }));
    let (_, digest2, theme2) = second;

    // 2. Adding `workspace.write` escalates permissions and must emit PermissionsChanged
    let mut manifest_escalated = manifest_v1.clone();
    manifest_escalated.capabilities.workspace = vec!["write".to_owned()];
    fs::write(
        plugin_dir.join("vibex-plugin.json"),
        serde_json::to_string_pretty(&manifest_escalated).expect("json"),
    )
    .expect("write escalated manifest");

    let third = evaluate_local_plugin_change(
        &manifest_v1.id,
        &plugin_dir,
        &manifest_v1,
        &digest2,
        &theme2,
    )
    .expect("permission expansion must emit event");
    match third.0 {
        PluginDevWatchEvent::PermissionsChanged { delta, .. } => {
            assert!(delta.has_escalated_permissions);
            assert_eq!(delta.added_permissions, vec!["workspace.write"]);
        }
        other => panic!("expected PermissionsChanged, got {other:?}"),
    }
}

#[test]
fn capability_intersection_blocks_private_hosts_on_public_plugins_and_omits_fs_process() {
    let mut caps = PluginCapabilities {
        storage: true,
        ..Default::default()
    };
    caps.network.hosts = vec![
        "api.github.com".to_owned(),
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "192.168.1.10".to_owned(),
    ];
    let manifest = sample_manifest(caps);
    let mut approved = BTreeMap::new();
    for key in manifest.capabilities.canonical_keys() {
        approved.insert(key, true);
    }

    let grants = EffectivePluginGrants::compute(
        &manifest,
        &approved,
        PluginSourceKind::Marketplace,
        &HostPolicyCeiling::default(),
    );
    assert_eq!(grants.allowed_http_hosts, vec!["api.github.com"]);

    let nsh_json: Value =
        serde_json::from_str(&grants.to_nsh_capabilities_json()).expect("valid caps json");
    assert!(nsh_json.get("fs").is_none());
    assert!(nsh_json.get("process").is_none());
    assert!(nsh_json.get("webview").is_none());
    assert!(nsh_json.get("application").is_none());
}

#[test]
fn custom_editor_glob_matching_prioritizes_default_over_option() {
    use vibex_core::{
        InstalledPlugin, PluginAutoUpdatePolicy, PluginCustomEditorContribution,
        PluginCustomEditorPriority, PluginLifecycleState, PluginTrustTier,
    };

    let (mut slots, _ui_rx, _watch_rx) = crate::plugin_slots::PluginSlotManager::new(None);
    let mut manifest = sample_manifest(PluginCapabilities::default());
    manifest.contributes.custom_editors = vec![
        PluginCustomEditorContribution {
            id: "csv-table-opt".to_owned(),
            title: "CSV Table (Option)".to_owned(),
            entry: "ui/csv.js".to_owned(),
            file_patterns: vec!["*.csv".to_owned()],
            priority: PluginCustomEditorPriority::Option,
        },
        PluginCustomEditorContribution {
            id: "csv-pro-default".to_owned(),
            title: "CSV Pro (Default)".to_owned(),
            entry: "ui/csv-pro.js".to_owned(),
            file_patterns: vec!["data/*.csv".to_owned()],
            priority: PluginCustomEditorPriority::Default,
        },
    ];
    slots.installed.push(InstalledPlugin {
        plugin_id: manifest.id.clone(),
        slug: manifest.slug.clone(),
        display_name: manifest.name.clone(),
        source_kind: PluginSourceKind::LocalDirectory,
        trust_tier: PluginTrustTier::LocalDev,
        category: PluginCategory::NativeUi,
        lifecycle_state: PluginLifecycleState::Enabled,
        installed_version: manifest.version.clone(),
        pinned_version: None,
        auto_update_policy: PluginAutoUpdatePolicy::Manual,
        expose_tools_to_agents: false,
        idle_keep_forever: false,
        source_uri: None,
        created_by_session_id: None,
        active_content_sha256: "0".repeat(64),
        manifest,
        last_used_at_ms: None,
        last_error_code: None,
        last_error_message: None,
        installed_at_ms: 0,
        updated_at_ms: 0,
    });

    let matched = slots.matching_custom_editors_for_path("data/sales.csv");
    assert_eq!(matched.len(), 2);
    assert_eq!(matched[0].editor_id, "csv-pro-default");
    assert_eq!(matched[1].editor_id, "csv-table-opt");
    assert!(
        slots
            .matching_custom_editors_for_path("src/main.rs")
            .is_empty()
    );
}

#[test]
fn slot_manager_effective_grants_fail_closed_when_grants_unloaded() {
    use vibex_core::{
        InstalledPlugin, PluginAutoUpdatePolicy, PluginLifecycleState, PluginTrustTier,
    };

    let (slots, _ui_rx, _watch_rx) = crate::plugin_slots::PluginSlotManager::new(None);
    let manifest = sample_manifest(PluginCapabilities {
        workspace: vec!["read".to_owned(), "write".to_owned()],
        git: vec!["read".to_owned(), "write".to_owned()],
        storage: true,
        ..Default::default()
    });
    let installed = InstalledPlugin {
        plugin_id: manifest.id.clone(),
        slug: manifest.slug.clone(),
        display_name: manifest.name.clone(),
        source_kind: PluginSourceKind::Marketplace,
        trust_tier: PluginTrustTier::Community,
        category: PluginCategory::NativeUi,
        lifecycle_state: PluginLifecycleState::Enabled,
        installed_version: manifest.version.clone(),
        pinned_version: None,
        auto_update_policy: PluginAutoUpdatePolicy::Default,
        expose_tools_to_agents: false,
        idle_keep_forever: false,
        source_uri: None,
        created_by_session_id: None,
        active_content_sha256: "0".repeat(64),
        manifest,
        last_used_at_ms: None,
        last_error_code: None,
        last_error_message: None,
        installed_at_ms: 0,
        updated_at_ms: 0,
    };

    let grants = slots.effective_grants_for(&installed);
    assert!(
        grants.granted_keys.is_empty(),
        "unloaded grants map must fail closed with zero granted capabilities"
    );
    assert!(!grants.has_rpc("vibex.workspace.writeFile"));
    assert!(!grants.has_rpc("vibex.git.commit"));
    assert!(!grants.has_rpc("vibex.storage.kv.set"));
}

#[test]
fn virtual_shims_and_bytecode_cache_compile_desktop_and_run_headless_quickjs() {
    use nsh_engine::BundleCode;
    use vibex_core::PluginUiShimProfile;

    use super::sandbox::build_sandboxed_bundle_for_surface;

    let tmp = sandbox_tempdir("vibex-plugin-shim-bc-");

    let manifest = sample_manifest(PluginCapabilities {
        storage: true,
        ..Default::default()
    });
    let grants = EffectivePluginGrants::compute(
        &manifest,
        &BTreeMap::from([("storage".to_owned(), true)]),
        PluginSourceKind::Marketplace,
        &HostPolicyCeiling::default(),
    );

    // 1. Desktop profile compiles every re-export in `@vibex/api` and `@vibex/ui`
    //    against the real `nsh_base::registry()` into authenticated bytecode.
    let desktop_js = br#"
        import { vibex, host, apiVersion } from "@vibex/api";
        import * as ui from "@vibex/ui";
        export const ready = Boolean(
            vibex && host && apiVersion === "1.0.0" &&
            typeof ui.View === "function" &&
            typeof ui.Button === "function" &&
            typeof ui.DataTable === "function" &&
            typeof ui.Editor === "function" &&
            typeof ui.signal === "function"
        );
    "#;
    let desktop_bundle = build_sandboxed_bundle_for_surface(
        &manifest.id,
        "ui/bundle.js",
        desktop_js,
        &grants,
        true,
        PluginUiShimProfile::Desktop,
        Some(tmp.path()),
    )
    .expect("desktop shim bundle");
    assert!(
        matches!(desktop_bundle.code, BundleCode::Bytecode(_)),
        "desktop bundle should compile to host-authenticated QuickJS bytecode"
    );
    assert_eq!(
        desktop_bundle.chunks.len(),
        vibex_core::plugin_virtual_shim_chunks(PluginUiShimProfile::Desktop).len()
    );

    // 2. Headless profile compiles & executes the same `@vibex/api` + `@vibex/ui`
    //    imports inside a real QuickJS Engine thread and invokes KV storage.
    let headless_js = br#"
        import { vibex, apiVersion } from "@vibex/api";
        import { View, Button, signal } from "@vibex/ui";
        const count = signal(2);
        count.set(count() + 1);
        vibex.storage.set("shim_check", {
            apiVersion,
            count: count(),
            hasView: typeof View === "function",
            hasButton: typeof Button === "function",
        });
    "#;
    let first_bundle = build_sandboxed_bundle_for_surface(
        &manifest.id,
        "ui/bundle.js",
        headless_js,
        &grants,
        true,
        PluginUiShimProfile::Headless,
        Some(tmp.path()),
    )
    .expect("first headless bundle");
    assert!(matches!(first_bundle.code, BundleCode::Bytecode(_)));

    // Second call must hit the verified disk cache and run cleanly in QuickJS.
    let cached_bundle = build_sandboxed_bundle_for_surface(
        &manifest.id,
        "ui/bundle.js",
        headless_js,
        &grants,
        true,
        PluginUiShimProfile::Headless,
        Some(tmp.path()),
    )
    .expect("cached headless bundle");
    assert!(matches!(cached_bundle.code, BundleCode::Bytecode(_)));

    let host_channel = HostChannel::new();
    let kv = Arc::new(PluginKvStore::in_memory());
    let diagnostics = PluginDiagnosticsRegistry::new();
    let ctx = Arc::new(PluginHostContext::new(
        manifest.id.clone(),
        manifest.version.clone(),
        PluginSlotKind::RightRail,
        "panel".to_owned(),
        manifest.clone(),
        grants,
        Arc::new(PluginSharedRuntimeState::default()),
        None,
        None,
        kv.clone(),
        diagnostics,
        None,
    ));
    attach_vibex_host_channel(&host_channel, ctx);

    let (_engine, errors) = run_headless_js(cached_bundle, plugin_sandbox_limits(), host_channel);

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(val) = kv.get("shim_check") {
            assert_eq!(
                val,
                json!({
                    "apiVersion": "1.0.0",
                    "count": 3,
                    "hasView": true,
                    "hasButton": true,
                })
            );
            break;
        }
        if let Ok(err) = errors.try_recv() {
            panic!("unexpected JS error during cached @vibex/api + @vibex/ui test: {err}");
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for cached @vibex/api + @vibex/ui bytecode bundle to write KV"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}
