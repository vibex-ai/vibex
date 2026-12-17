//! Zero-subprocess lightweight local model reader for CLIs whose configured
//! models can be read directly from user config files without opening an
//! ephemeral ACP discovery session.
//!
//! Supported native config sources:
//! - OpenCode: `~/.config/opencode/opencode.json` (`model`, `small_model`, `provider.*.models`)
//! - Hermes: `~/.hermes/config.yaml` / `~/.hermes/settings.json` (`model`, `models`)
//! - Pi: `~/.pi/agent/settings.json` (`defaultModel`, `model`, `models`)
//! - Cursor: `~/.cursor/cli-config.json` (`model`, `models`)

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde_json::Value;
use vibex_core::{AgentAuthModelDescriptor, AgentId};

/// Reads configured model descriptors directly from local native CLI config
/// files without spawning any subprocess or ACP session.
pub fn discover_lightweight_models(
    agent_id: &AgentId,
    home_dir: &Path,
) -> Vec<AgentAuthModelDescriptor> {
    let mut ids = BTreeSet::new();
    match agent_id.as_str() {
        "opencode" => {
            let paths = [
                home_dir
                    .join(".config")
                    .join("opencode")
                    .join("opencode.json"),
                home_dir.join(".opencode").join("opencode.json"),
            ];
            for path in paths {
                if let Ok(raw) = fs::read_to_string(&path)
                    && let Ok(value) = serde_json::from_str::<Value>(&raw)
                {
                    extract_opencode_models(&value, &mut ids);
                }
            }
        }
        "hermes" => {
            let json_path = home_dir.join(".hermes").join("settings.json");
            if let Ok(raw) = fs::read_to_string(&json_path)
                && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
            let yaml_path = home_dir.join(".hermes").join("config.yaml");
            if let Ok(raw) = fs::read_to_string(&yaml_path) {
                extract_simple_yaml_models(&raw, &mut ids);
            }
        }
        "pi" => {
            let path = home_dir.join(".pi").join("agent").join("settings.json");
            if let Ok(raw) = fs::read_to_string(&path)
                && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
            }
        }
        "cursor" => {
            let path = home_dir.join(".cursor").join("cli-config.json");
            if let Ok(raw) = fs::read_to_string(&path)
                && let Ok(value) = serde_json::from_str::<Value>(&raw)
            {
                extract_generic_json_models(&value, &mut ids);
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
}
