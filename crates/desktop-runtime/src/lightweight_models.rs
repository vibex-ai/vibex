//! Zero-subprocess lightweight local model reader for CLIs whose configured
//! models can be read directly from user config files without opening an
//! ephemeral ACP discovery session.
//!
//! Supported native config sources:
//! - OpenCode: `~/.config/opencode/opencode.json` (`model`, `small_model`, `provider.*.models`)
//! - Hermes: `${HERMES_HOME:-~/.hermes}/{config.yaml,settings.json}` (`model`, `models`)
//! - Pi: `${PI_CODING_AGENT_DIR:-~/.pi/agent}/settings.json` (`defaultModel`, `model`, `models`)
//! - Cursor: `~/.cursor/cli-config.json` (`model`, `models`)
//! - DeepSeek Harness: `${DSH_HOME:-~/.dsh}/{acp-standalone-model.json,settings.yaml}`
//! - Cline: `~/.cline/data/globalState.json` (`actModeApiModelId`, `planModeApiModelId`)
//! - CodeBuddy Code: `~/.codebuddy/settings.json` (`model`, `defaultModel`, `models`)
//! - Gemini CLI: `~/.gemini/settings.json` (`model.name` or `model`)

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use vibex_core::{AgentAuthModelDescriptor, AgentId, ShellEnvSource};

use crate::bounded_fs;
use crate::shell_env::HostShellEnvSnapshot;

const MAX_EXTERNAL_CLI_CONFIG_BYTES: usize = 4 * 1024 * 1024;

#[cfg_attr(not(test), allow(dead_code))]
fn empty_host_env() -> HostShellEnvSnapshot {
    HostShellEnvSnapshot {
        source: ShellEnvSource::FallbackProcessEnv,
        search_paths: Vec::new(),
        vars: BTreeMap::new(),
    }
}

/// Reads configured model descriptors directly from local native CLI config
/// files without spawning any subprocess or ACP session.
#[cfg_attr(not(test), allow(dead_code))]
pub fn discover_lightweight_models(
    agent_id: &AgentId,
    home_dir: &Path,
) -> Vec<AgentAuthModelDescriptor> {
    discover_lightweight_models_with_env(agent_id, home_dir, &empty_host_env())
}

/// Variant of [`discover_lightweight_models`] that also honors host-shell
/// directory overrides (`PI_CODING_AGENT_DIR`, `DSH_HOME`, `HERMES_HOME`,
/// `XDG_CONFIG_HOME`).
pub fn discover_lightweight_models_with_env(
    agent_id: &AgentId,
    home_dir: &Path,
    host_env: &HostShellEnvSnapshot,
) -> Vec<AgentAuthModelDescriptor> {
    let env_dir = |key: &str| {
        host_env
            .get(key)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let mut ids = BTreeSet::new();
    match agent_id.as_str() {
        "opencode" => {
            let xdg_config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home_dir.join(".config"));
            let paths = [
                xdg_config.join("opencode").join("opencode.json"),
                home_dir
                    .join(".config")
                    .join("opencode")
                    .join("opencode.json"),
                home_dir.join(".opencode").join("opencode.json"),
            ];
            for path in paths {
                if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                    &path,
                    MAX_EXTERNAL_CLI_CONFIG_BYTES,
                ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
                {
                    extract_opencode_models(&value, &mut ids);
                }
            }
        }
        "hermes" => {
            let hermes_dir = env_dir("HERMES_HOME").unwrap_or_else(|| home_dir.join(".hermes"));
            let json_path = hermes_dir.join("settings.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &json_path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
            let yaml_path = hermes_dir.join("config.yaml");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &yaml_path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) {
                extract_simple_yaml_models(&raw, &mut ids);
            }
        }
        "pi" => {
            let pi_dir = env_dir("PI_CODING_AGENT_DIR")
                .unwrap_or_else(|| home_dir.join(".pi").join("agent"));
            let path = pi_dir.join("settings.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
        }
        "cursor" => {
            let path = home_dir.join(".cursor").join("cli-config.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
        }
        "deepseek-harness" => {
            let dsh_dir = env_dir("DSH_HOME").unwrap_or_else(|| home_dir.join(".dsh"));
            let standalone = dsh_dir.join("acp-standalone-model.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &standalone,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                for key in ["model", "model_id", "modelId"] {
                    if let Some(model) = value.get(key).and_then(Value::as_str) {
                        push_model_id(&mut ids, model);
                    }
                }
            }
            let yaml_path = dsh_dir.join("settings.yaml");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &yaml_path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) {
                extract_simple_yaml_models(&raw, &mut ids);
            }
        }
        "cline" => {
            let path = home_dir
                .join(".cline")
                .join("data")
                .join("globalState.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                for key in ["actModeApiModelId", "planModeApiModelId"] {
                    if let Some(model) = value.get(key).and_then(Value::as_str) {
                        push_model_id(&mut ids, model);
                    }
                }
            }
        }
        "codebuddy-code" => {
            let path = home_dir.join(".codebuddy").join("settings.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
        }
        "gemini" => {
            let path = home_dir.join(".gemini").join("settings.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
                && let Some(model) = value
                    .get("model")
                    .and_then(|m| m.get("name").or(Some(m)))
                    .and_then(Value::as_str)
            {
                push_model_id(&mut ids, model);
            }
        }
        "qwen-code" => {
            let dir = env_dir("QWEN_CODE_HOME")
                .or_else(|| env_dir("QWEN_HOME"))
                .unwrap_or_else(|| home_dir.join(".qwen"));
            let path = dir.join("settings.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
        }
        "goose" => {
            let xdg_config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home_dir.join(".config"));
            let path = env_dir("GOOSE_HOME")
                .unwrap_or_else(|| xdg_config.join("goose"))
                .join("config.yaml");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) {
                extract_simple_yaml_models(&raw, &mut ids);
            }
        }
        "qoder" | "qoder-cn" => {
            let dir = if agent_id.as_str() == "qoder-cn" {
                env_dir("QODERCN_CONFIG_DIR").unwrap_or_else(|| home_dir.join(".qoder-cn"))
            } else {
                env_dir("QODER_CONFIG_DIR").unwrap_or_else(|| home_dir.join(".qoder"))
            };
            let path = dir.join("settings.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
        }
        "omp" => {
            let xdg_config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home_dir.join(".config"));
            let dir = env_dir("OMP_CONFIG_DIR").unwrap_or_else(|| xdg_config.join("omp"));
            for name in ["settings.json", "models.json"] {
                let path = dir.join(name);
                if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                    &path,
                    MAX_EXTERNAL_CLI_CONFIG_BYTES,
                ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
                {
                    extract_generic_json_models(&value, &mut ids);
                }
            }
        }
        "kimchi" => {
            let xdg_config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home_dir.join(".config"));
            let dir = env_dir("KIMCHI_CODING_AGENT_DIR")
                .unwrap_or_else(|| xdg_config.join("kimchi").join("harness"));
            for name in ["settings.json", "models.json"] {
                let path = dir.join(name);
                if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                    &path,
                    MAX_EXTERNAL_CLI_CONFIG_BYTES,
                ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
                {
                    extract_generic_json_models(&value, &mut ids);
                }
            }
        }
        "openclaw" => {
            let xdg_config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home_dir.join(".config"));
            let dir = env_dir("OPENCLAW_HOME").unwrap_or_else(|| xdg_config.join("openclaw"));
            let path = dir.join("openclaw.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
        }
        "crush" => {
            let xdg_config = env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home_dir.join(".config"));
            let path = xdg_config.join("crush").join("crush.json");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
        }
        "aider" => {
            let path = home_dir.join(".aider.conf.yml");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) {
                extract_simple_yaml_models(&raw, &mut ids);
            }
        }
        "jcode" => {
            let dir = env_dir("JCODE_HOME").unwrap_or_else(|| home_dir.join(".jcode"));
            let path = dir.join("config.toml");
            if let Ok(raw) = bounded_fs::read_regular_file_to_string_bounded(
                &path,
                MAX_EXTERNAL_CLI_CONFIG_BYTES,
            ) {
                extract_jcode_toml_models(&raw, &mut ids);
            }
        }
        _ => {}
    }

    ids.into_iter()
        .map(|model_id| AgentAuthModelDescriptor {
            label: model_id.clone(),
            model_id,
            reasoning_efforts: Vec::new(),
            modes: Vec::new(),
            features: Vec::new(),
        })
        .collect()
}

fn push_model_id(ids: &mut BTreeSet<String>, raw: &str) {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if !trimmed.is_empty() && trimmed.len() <= 160 && !trimmed.contains('\n') {
        ids.insert(trimmed.to_string());
    }
}

fn extract_jcode_toml_models(raw: &str, ids: &mut BTreeSet<String>) {
    let mut section = String::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed
                .trim_matches(|ch| ch == '[' || ch == ']')
                .trim()
                .to_string();
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.split('#').next().unwrap_or("").trim();
        let is_default_model =
            key == "default_model" && (section == "provider" || section.starts_with("providers."));
        let is_named_model_id =
            key == "id" && section.starts_with("providers.") && section.ends_with(".models");
        if is_default_model || is_named_model_id {
            push_model_id(ids, value);
        }
    }
}

fn extract_opencode_models(value: &Value, ids: &mut BTreeSet<String>) {
    for key in ["model", "small_model", "defaultModel"] {
        if let Some(model) = value.get(key).and_then(Value::as_str) {
            push_model_id(ids, model);
        }
    }
    if let Some(providers) = value.get("provider").and_then(Value::as_object) {
        for (provider_key, provider_cfg) in providers {
            if let Some(models) = provider_cfg.get("models").and_then(Value::as_object) {
                for model_key in models.keys() {
                    if model_key.contains('/') {
                        push_model_id(ids, model_key);
                    } else {
                        push_model_id(ids, &format!("{provider_key}/{model_key}"));
                    }
                }
            }
        }
    }
}

fn extract_generic_json_models(value: &Value, ids: &mut BTreeSet<String>) {
    for key in ["defaultModel", "default_model", "model"] {
        if let Some(model) = value.get(key).and_then(Value::as_str) {
            push_model_id(ids, model);
        }
    }
    if let Some(models) = value.get("models") {
        match models {
            Value::Array(items) => {
                for item in items {
                    if let Some(s) = item.as_str() {
                        push_model_id(ids, s);
                    } else if let Some(s) = item
                        .get("id")
                        .or_else(|| item.get("model"))
                        .and_then(Value::as_str)
                    {
                        push_model_id(ids, s);
                    }
                }
            }
            Value::Object(map) => {
                for key in map.keys() {
                    push_model_id(ids, key);
                }
            }
            _ => {}
        }
    }
}

fn extract_simple_yaml_models(raw: &str, ids: &mut BTreeSet<String>) {
    let mut in_models_list = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') {
            in_models_list = false;
        }
        if let Some(rest) = trimmed
            .strip_prefix("model:")
            .or_else(|| trimmed.strip_prefix("default_model:"))
        {
            let value = rest.split('#').next().unwrap_or("").trim();
            if !value.is_empty() {
                push_model_id(ids, value);
            }
            continue;
        }
        if trimmed == "models:" {
            in_models_list = true;
            continue;
        }
        if in_models_list && let Some(item) = trimmed.strip_prefix('-') {
            let value = item.split('#').next().unwrap_or("").trim();
            if !value.is_empty() {
                push_model_id(ids, value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reads_opencode_models_without_subprocess() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir
            .path()
            .join(".config")
            .join("opencode")
            .join("opencode.json");
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(
            &path,
            r#"{
                "model": "anthropic/claude-sonnet-4-5",
                "small_model": "openai/gpt-4o-mini",
                "provider": {
                    "openrouter": {
                        "models": {
                            "deepseek/deepseek-r1": {}
                        }
                    },
                    "anthropic": {
                        "models": {
                            "claude-opus-4-1": {}
                        }
                    }
                }
            }"#,
        )
        .expect("write");

        let models = discover_lightweight_models(&AgentId::parse("opencode").unwrap(), dir.path());
        let ids: Vec<&str> = models.iter().map(|m| m.model_id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "anthropic/claude-opus-4-1",
                "anthropic/claude-sonnet-4-5",
                "deepseek/deepseek-r1",
                "openai/gpt-4o-mini",
            ]
        );
    }

    #[test]
    fn reads_hermes_pi_and_cursor_models() {
        let dir = tempfile::tempdir().expect("tempdir");

        let hermes_yaml = dir.path().join(".hermes").join("config.yaml");
        fs::create_dir_all(hermes_yaml.parent().expect("parent")).expect("mkdir");
        fs::write(
            &hermes_yaml,
            "model: claude-sonnet-4-5 # primary\nmodels:\n  - gpt-5\n  - gemini-2.5-pro\n",
        )
        .expect("write hermes");
        let hermes = discover_lightweight_models(&AgentId::parse("hermes").unwrap(), dir.path());
        assert_eq!(
            hermes
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["claude-sonnet-4-5", "gemini-2.5-pro", "gpt-5"]
        );

        let pi_json = dir.path().join(".pi").join("agent").join("settings.json");
        fs::create_dir_all(pi_json.parent().expect("parent")).expect("mkdir");
        fs::write(
            &pi_json,
            r#"{"defaultModel": "claude-sonnet-4-5", "models": [{"id": "o3-mini"}]}"#,
        )
        .expect("write pi");
        let pi = discover_lightweight_models(&AgentId::parse("pi").unwrap(), dir.path());
        assert_eq!(
            pi.iter().map(|m| m.model_id.as_str()).collect::<Vec<_>>(),
            vec!["claude-sonnet-4-5", "o3-mini"]
        );

        let cursor_json = dir.path().join(".cursor").join("cli-config.json");
        fs::create_dir_all(cursor_json.parent().expect("parent")).expect("mkdir");
        fs::write(&cursor_json, r#"{"model": "cursor-fast"}"#).expect("write cursor");
        let cursor = discover_lightweight_models(&AgentId::parse("cursor").unwrap(), dir.path());
        assert_eq!(
            cursor
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["cursor-fast"]
        );
    }

    #[test]
    fn reads_deepseek_cline_codebuddy_and_gemini_models() {
        let dir = tempfile::tempdir().expect("tempdir");

        // DeepSeek Harness (`DSH_HOME` override)
        let custom_dsh = dir.path().join("custom-dsh");
        fs::create_dir_all(&custom_dsh).expect("mkdir dsh");
        fs::write(
            custom_dsh.join("acp-standalone-model.json"),
            r#"{"model":"deepseek-reasoner"}"#,
        )
        .expect("write dsh standalone");
        fs::write(
            custom_dsh.join("settings.yaml"),
            "default_model: deepseek-chat\n",
        )
        .expect("write dsh yaml");
        let mut dsh_env = empty_host_env();
        dsh_env.vars.insert(
            "DSH_HOME".to_string(),
            custom_dsh.to_string_lossy().to_string(),
        );
        let dsh = discover_lightweight_models_with_env(
            &AgentId::parse("deepseek-harness").unwrap(),
            dir.path(),
            &dsh_env,
        );
        assert_eq!(
            dsh.iter().map(|m| m.model_id.as_str()).collect::<Vec<_>>(),
            vec!["deepseek-chat", "deepseek-reasoner"]
        );

        // Cline
        let cline_state = dir
            .path()
            .join(".cline")
            .join("data")
            .join("globalState.json");
        fs::create_dir_all(cline_state.parent().expect("parent")).expect("mkdir cline");
        fs::write(
            &cline_state,
            r#"{"actModeApiModelId":"claude-sonnet-4-6","planModeApiModelId":"claude-opus-4-6"}"#,
        )
        .expect("write cline");
        let cline = discover_lightweight_models(&AgentId::parse("cline").unwrap(), dir.path());
        assert_eq!(
            cline
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["claude-opus-4-6", "claude-sonnet-4-6"]
        );

        // CodeBuddy Code
        let cb_settings = dir.path().join(".codebuddy").join("settings.json");
        fs::create_dir_all(cb_settings.parent().expect("parent")).expect("mkdir codebuddy");
        fs::write(&cb_settings, r#"{"defaultModel":"hunyuan-turbo"}"#).expect("write cb");
        let cb =
            discover_lightweight_models(&AgentId::parse("codebuddy-code").unwrap(), dir.path());
        assert_eq!(
            cb.iter().map(|m| m.model_id.as_str()).collect::<Vec<_>>(),
            vec!["hunyuan-turbo"]
        );

        // Gemini CLI
        let gemini_settings = dir.path().join(".gemini").join("settings.json");
        fs::create_dir_all(gemini_settings.parent().expect("parent")).expect("mkdir gemini");
        fs::write(&gemini_settings, r#"{"model":{"name":"gemini-2.5-pro"}}"#)
            .expect("write gemini");
        let gemini = discover_lightweight_models(&AgentId::parse("gemini").unwrap(), dir.path());
        assert_eq!(
            gemini
                .iter()
                .map(|m| m.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["gemini-2.5-pro"]
        );
    }

    #[test]
    fn bounded_cli_config_discovery_follows_regular_symlinks_and_skips_oversize_dir_and_fifo() {
        let dir = tempfile::tempdir().expect("tempdir");

        // Directory in place of config file is ignored cleanly.
        let cursor_dir_as_file = dir.path().join(".cursor").join("cli-config.json");
        fs::create_dir_all(&cursor_dir_as_file).expect("mkdir cursor");
        assert!(
            discover_lightweight_models(&AgentId::parse("cursor").unwrap(), dir.path()).is_empty()
        );

        // Oversized (> 4 MiB) config file is rejected without loading models.
        let crush_path = dir.path().join(".config").join("crush").join("crush.json");
        fs::create_dir_all(crush_path.parent().expect("parent")).expect("mkdir crush");
        let oversize_file = fs::File::create(&crush_path).expect("create crush.json");
        oversize_file
            .set_len((MAX_EXTERNAL_CLI_CONFIG_BYTES as u64) + 1)
            .expect("set_len");
        assert!(
            discover_lightweight_models(&AgentId::parse("crush").unwrap(), dir.path()).is_empty()
        );

        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt as _;
            use std::os::unix::fs::symlink;

            // Dotfile symlink to regular file continues to work.
            let target = dir.path().join("dotfiles-aider.yml");
            fs::write(&target, "model: deepseek-chat\n").expect("write target");
            symlink(&target, dir.path().join(".aider.conf.yml")).expect("symlink aider");
            let aider = discover_lightweight_models(&AgentId::parse("aider").unwrap(), dir.path());
            assert_eq!(
                aider
                    .iter()
                    .map(|m| m.model_id.as_str())
                    .collect::<Vec<_>>(),
                vec!["deepseek-chat"]
            );

            // FIFO at config path is rejected without blocking via O_NONBLOCK.
            let gemini_dir = dir.path().join(".gemini");
            fs::create_dir_all(&gemini_dir).expect("mkdir gemini");
            let fifo = gemini_dir.join("settings.json");
            let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
            let rc = unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) };
            assert_eq!(rc, 0, "mkfifo should succeed");
            assert!(
                discover_lightweight_models(&AgentId::parse("gemini").unwrap(), dir.path())
                    .is_empty()
            );
        }
    }
}
