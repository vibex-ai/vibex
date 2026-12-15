//! Secret-scan hook: filename heuristics plus the shared content rules from
//! `vibex-bot`'s redaction set. Findings carry a rule id and location only.

/// Classifies a file name that usually holds credentials.
pub fn filename_secret_rule(rel_path: &str) -> Option<&'static str> {
    let name = rel_path
        .rsplit('/')
        .next()
        .unwrap_or(rel_path)
        .to_ascii_lowercase();
    if name == ".env"
        || (name.starts_with(".env.")
            && !matches!(
                name.as_str(),
                ".env.example" | ".env.sample" | ".env.template" | ".env.dist"
            ))
    {
        return Some("filename.dotenv");
    }
    if name.ends_with(".pem") {
        return Some("filename.pem");
    }
    if name.ends_with(".p12") || name.ends_with(".pfx") {
        return Some("filename.pkcs12");
    }
    if name.starts_with("id_") && !name.contains('.') {
        return Some("filename.ssh_private_key");
    }
    if name.starts_with("credentials") && name.ends_with(".json") {
        return Some("filename.credentials_json");
    }
    None
}

/// Returns `(rule_id, line)` for every secret rule matching `content`.
pub fn scan_content_for_secrets(content: &[u8]) -> Vec<(&'static str, u32)> {
    let text = String::from_utf8_lossy(content);
    vibex_bot::find_secret_matches(&text)
        .into_iter()
        .map(|found| (found.rule_id, found.line))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_rules_cover_spec_patterns() {
        assert_eq!(filename_secret_rule(".env"), Some("filename.dotenv"));
        assert_eq!(
            filename_secret_rule("app/.env.local"),
            Some("filename.dotenv")
        );
        assert_eq!(filename_secret_rule(".env.example"), None);
        assert_eq!(
            filename_secret_rule("certs/server.pem"),
            Some("filename.pem")
        );
        assert_eq!(
            filename_secret_rule("x/client.p12"),
            Some("filename.pkcs12")
        );
        assert_eq!(
            filename_secret_rule(".ssh/id_ed25519"),
            Some("filename.ssh_private_key")
        );
        assert_eq!(filename_secret_rule(".ssh/id_ed25519.pub"), None);
        assert_eq!(filename_secret_rule("src/id_utils.rs"), None);
        assert_eq!(
            filename_secret_rule("gcp/credentials-prod.json"),
            Some("filename.credentials_json")
        );
        assert_eq!(filename_secret_rule("src/main.rs"), None);
    }

    #[test]
    fn content_scan_reports_rule_and_line_never_value() {
        let content = b"A=1\nGITHUB_TOKEN=ghp_1234567890abcdefghij1234567890\n";
        let found = scan_content_for_secrets(content);
        assert!(found.contains(&("content.provider_token", 2)));
        assert!(!format!("{found:?}").contains("ghp_"));
    }
}
