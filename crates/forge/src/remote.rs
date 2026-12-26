//! Git remote URL parsing, SSH config host alias resolution, `CODEOWNERS`
//! matching, and repository PR/Issue template discovery.

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};

use url::Url;
use vibex_core::{ForgeKind, ForgeRepoConventions, ForgeRepoRef};

use crate::error::{ForgeError, ForgeResult};

/// Maximum size of `~/.ssh/config` read when resolving SSH host aliases (512 KiB).
const MAX_SSH_CONFIG_BYTES: u64 = 512 * 1024;
/// Maximum size of a discovered PR/MR template file (256 KiB).
const MAX_PR_TEMPLATE_BYTES: u64 = 256 * 1024;
/// Maximum size of a discovered `CODEOWNERS` file (1 MiB).
const MAX_CODEOWNERS_BYTES: u64 = 1024 * 1024;
/// Maximum directory entries inspected inside `.github/ISSUE_TEMPLATE`.
const MAX_ISSUE_TEMPLATE_DIR_ENTRIES: usize = 512;
/// Maximum issue template filenames returned from `.github/ISSUE_TEMPLATE`.
const MAX_ISSUE_TEMPLATE_FILES: usize = 128;

/// Parses an HTTPS, `ssh://`, or SCP-style git remote URL into a canonical `ForgeRepoRef`.
///
/// Optionally resolves SSH `Host` aliases against `ssh_config_text` (from `~/.ssh/config`).
pub fn parse_remote_url(
    raw_url: &str,
    remote_name: &str,
    ssh_config_text: Option<&str>,
    kind_override: Option<ForgeKind>,
) -> ForgeResult<ForgeRepoRef> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(ForgeError::RemoteResolution("empty remote URL".to_string()));
    }

    let (raw_host, raw_path, is_ssh) = if trimmed.contains("://") {
        let parsed = Url::parse(trimmed)
            .map_err(|e| ForgeError::RemoteResolution(format!("invalid remote URL: {e}")))?;
        let host = parsed
            .host_str()
            .ok_or_else(|| ForgeError::RemoteResolution("remote URL missing host".to_string()))?
            .to_string();
        let is_ssh = parsed.scheme().eq_ignore_ascii_case("ssh")
            || parsed.scheme().eq_ignore_ascii_case("git+ssh");
        (
            host,
            parsed.path().trim_start_matches('/').to_string(),
            is_ssh,
        )
    } else if let Some((left, right)) = trimmed.split_once(':') {
        // SCP syntax: `[user@]host:owner/repo[.git]`
        let host = left.rsplit_once('@').map(|(_, h)| h).unwrap_or(left);
        if host.is_empty() || host.contains('/') {
            return Err(ForgeError::RemoteResolution(format!(
                "unsupported remote URL format: {trimmed}"
            )));
        }
        (
            host.to_string(),
            right.trim_start_matches('/').to_string(),
            true,
        )
    } else {
        return Err(ForgeError::RemoteResolution(format!(
            "unsupported remote URL format: {trimmed}"
        )));
    };

    let normalized_raw = normalize_forge_host(&raw_host);
    let resolved_host = if is_ssh && !is_well_known_forge_host(&normalized_raw) {
        match ssh_config_text.and_then(|cfg| resolve_ssh_hostname(cfg, &raw_host)) {
            Some(ssh_target) => {
                let normalized_target = normalize_forge_host(&ssh_target);
                // Keep a real DNS hostname when `~/.ssh/config` only overrides `HostName`
                // with a raw IP address for routing or proxy purposes.
                if normalized_raw.contains('.')
                    && normalized_raw.parse::<std::net::IpAddr>().is_err()
                    && normalized_target.parse::<std::net::IpAddr>().is_ok()
                {
                    normalized_raw
                } else {
                    normalized_target
                }
            }
            None => normalized_raw,
        }
    } else {
        normalized_raw
    };

    let clean_path = raw_path
        .trim_end_matches('/')
        .strip_suffix(".git")
        .unwrap_or(raw_path.trim_end_matches('/'));

    let segments: Vec<&str> = clean_path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() < 2 {
        return Err(ForgeError::RemoteResolution(format!(
            "remote path '{clean_path}' does not contain owner/repo"
        )));
    }

    let name = (*segments.last().unwrap()).to_string();
    let owner = segments[..segments.len() - 1].join("/");
    let kind = kind_override.unwrap_or_else(|| infer_forge_kind(&resolved_host));

    Ok(ForgeRepoRef {
        kind,
        host: resolved_host,
        owner,
        name,
        remote_name: remote_name.to_string(),
    })
}

/// Normalizes transport-specific SSH hostnames to their canonical Forge API/web host.
///
/// For example, GitHub's official SSH-over-HTTPS endpoint `ssh.github.com` maps to
/// `github.com`, and GitLab's `altssh.gitlab.com` maps to `gitlab.com`.
pub fn normalize_forge_host(host: &str) -> String {
    let lower = host.trim().trim_end_matches('.').to_ascii_lowercase();
    match lower.as_str() {
        "ssh.github.com" => "github.com".to_string(),
        "altssh.gitlab.com" => "gitlab.com".to_string(),
        "altssh.bitbucket.org" => "bitbucket.org".to_string(),
        _ => lower,
    }
}

fn is_well_known_forge_host(host: &str) -> bool {
    matches!(
        host,
        "github.com" | "gitlab.com" | "codeberg.org" | "gitee.com" | "bitbucket.org"
    )
}

/// Infers `ForgeKind` from a normalized lowercase host name.
pub fn infer_forge_kind(host: &str) -> ForgeKind {
    let lower = normalize_forge_host(host);
    if lower == "github.com" || lower.ends_with(".github.com") || lower.contains("github") {
        ForgeKind::GitHub
    } else if lower == "gitlab.com" || lower.ends_with(".gitlab.com") || lower.contains("gitlab") {
        ForgeKind::GitLab
    } else if lower == "codeberg.org" || lower.contains("forgejo") {
        ForgeKind::Forgejo
    } else if lower.contains("gitea") {
        ForgeKind::Gitea
    } else if lower == "gitee.com" || lower.ends_with(".gitee.com") {
        ForgeKind::Gitee
    } else if lower == "bitbucket.org" || lower.ends_with(".bitbucket.org") {
        ForgeKind::Bitbucket
    } else {
        // Enterprise self-hosted installations default to GitHub Enterprise unless overridden.
        ForgeKind::GitHub
    }
}

/// Resolves an SSH `Host` alias to its `HostName` directive from `~/.ssh/config` content.
pub fn resolve_ssh_hostname(ssh_config: &str, alias: &str) -> Option<String> {
    let alias_lower = alias.trim().to_ascii_lowercase();
    let mut in_matching_block = false;
    for raw_line in ssh_config.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        if key.eq_ignore_ascii_case("host") {
            in_matching_block = parts.any(|pattern| {
                !pattern.contains('*')
                    && !pattern.contains('?')
                    && pattern.eq_ignore_ascii_case(&alias_lower)
            });
        } else if in_matching_block
            && key.eq_ignore_ascii_case("hostname")
            && let Some(value) = parts.next()
        {
            return Some(value.to_string());
        }
    }
    None
}

/// Reads a regular file (following symlinks for user-managed dotfiles such as
/// Stow/chezmoi/Home Manager) up to `max_bytes` without blocking on FIFOs or devices.
fn read_bounded_regular_file(path: &Path, max_bytes: u64) -> Option<String> {
    let stat = std::fs::metadata(path).ok()?;
    if !stat.file_type().is_file() || stat.len() > max_bytes {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let fstat = file.metadata().ok()?;
    if !fstat.file_type().is_file() || fstat.len() > max_bytes {
        return None;
    }
    let initial_cap = usize::try_from(fstat.len().min(64 * 1024)).unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > max_bytes {
        return None;
    }
    String::from_utf8(buf).ok()
}

/// Reads a UTF-8 regular file strictly confined inside `workspace_root`,
/// rejecting any symlinked root, intermediate directory, or leaf target and
/// verifying `(dev, ino)` identity on Unix to prevent TOCTOU symlink swaps.
fn read_confined_workspace_text(
    workspace_root: &Path,
    rel: &str,
    max_bytes: u64,
) -> Option<String> {
    let root_meta = std::fs::symlink_metadata(workspace_root).ok()?;
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return None;
    }

    let mut components = Path::new(rel).components().peekable();
    let mut current = workspace_root.to_path_buf();
    let mut leaf_meta = None;
    while let Some(component) = components.next() {
        let Component::Normal(part) = component else {
            return None;
        };
        current.push(part);
        let meta = std::fs::symlink_metadata(&current).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
        if components.peek().is_some() {
            if !meta.file_type().is_dir() {
                return None;
            }
        } else {
            if !meta.file_type().is_file() || meta.len() > max_bytes {
                return None;
            }
            leaf_meta = Some(meta);
        }
    }
    #[cfg_attr(not(unix), allow(unused_variables))]
    let lstat = leaf_meta?;

    let file = std::fs::File::open(&current).ok()?;
    let fstat = file.metadata().ok()?;
    if !fstat.file_type().is_file() || fstat.len() > max_bytes {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (lstat.dev(), lstat.ino()) != (fstat.dev(), fstat.ino()) {
            return None;
        }
    }

    let initial_cap = usize::try_from(fstat.len().min(64 * 1024)).unwrap_or(0);
    let mut buf = Vec::with_capacity(initial_cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > max_bytes {
        return None;
    }
    String::from_utf8(buf).ok()
}

/// Resolves a subdirectory strictly confined inside `workspace_root`, rejecting
/// any symlinked root or path component.
fn confined_workspace_dir(workspace_root: &Path, segments: &[&str]) -> Option<PathBuf> {
    let root_meta = std::fs::symlink_metadata(workspace_root).ok()?;
    if root_meta.file_type().is_symlink() || !root_meta.file_type().is_dir() {
        return None;
    }
    let mut current = workspace_root.to_path_buf();
    for segment in segments {
        current.push(segment);
        let meta = std::fs::symlink_metadata(&current).ok()?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return None;
        }
    }
    Some(current)
}

/// Reads `~/.ssh/config` if available on disk (best effort).
pub fn read_default_ssh_config() -> Option<String> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)?;
    read_bounded_regular_file(&home.join(".ssh").join("config"), MAX_SSH_CONFIG_BYTES)
}

/// Discovers local git remotes by parsing `.git/config` or invoking `git remote -v`.
/// Prefers `upstream` only when explicitly requested; defaults to `origin`, then first remote.
pub fn select_preferred_remote(
    remotes: &[(String, String)],
    preferred_remote_name: Option<&str>,
    ssh_config_text: Option<&str>,
) -> ForgeResult<ForgeRepoRef> {
    if remotes.is_empty() {
        return Err(ForgeError::RemoteResolution(
            "no git remotes configured in workspace".to_string(),
        ));
    }

    let ordered_names: Vec<&str> = match preferred_remote_name {
        Some(name) => vec![name, "origin", "upstream"],
        None => vec!["origin", "upstream"],
    };

    for target in ordered_names {
        if let Some((name, url)) = remotes.iter().find(|(n, _)| n == target)
            && let Ok(parsed) = parse_remote_url(url, name, ssh_config_text, None)
        {
            return Ok(parsed);
        }
    }

    for (name, url) in remotes {
        if let Ok(parsed) = parse_remote_url(url, name, ssh_config_text, None) {
            return Ok(parsed);
        }
    }

    Err(ForgeError::RemoteResolution(
        "could not parse any git remote URL".to_string(),
    ))
}

/// Parses `git remote -v` stdout into deduplicated `(remote_name, fetch_url)` pairs.
pub fn parse_git_remote_v(stdout: &str) -> Vec<(String, String)> {
    let mut map: HashMap<String, String> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        let name = parts[0].to_string();
        let url = parts[1].to_string();
        let is_fetch = parts.get(2).is_none_or(|kind| *kind == "(fetch)");
        match map.entry(name) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                order.push(slot.key().clone());
                slot.insert(url);
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                if is_fetch {
                    slot.insert(url);
                }
            }
        }
    }
    order
        .into_iter()
        .filter_map(|name| map.remove(&name).map(|url| (name, url)))
        .collect()
}

/// Discovers PR template, Issue templates, and `CODEOWNERS`-matched reviewers from a workspace root.
pub fn discover_repo_conventions(
    workspace_root: &Path,
    changed_paths: &[String],
) -> ForgeRepoConventions {
    let pr_template_candidates = [
        ".github/pull_request_template.md",
        ".github/PULL_REQUEST_TEMPLATE.md",
        "docs/pull_request_template.md",
        "PULL_REQUEST_TEMPLATE.md",
        ".gitlab/merge_request_templates/Default.md",
    ];
    let pr_template = pr_template_candidates.iter().find_map(|rel| {
        read_confined_workspace_text(workspace_root, rel, MAX_PR_TEMPLATE_BYTES)
            .filter(|s| !s.trim().is_empty())
    });

    let mut issue_templates = Vec::new();
    if let Some(issue_dir) = confined_workspace_dir(workspace_root, &[".github", "ISSUE_TEMPLATE"])
        && let Ok(entries) = std::fs::read_dir(&issue_dir)
    {
        for entry in entries.flatten().take(MAX_ISSUE_TEMPLATE_DIR_ENTRIES) {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() || !file_type.is_file() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str()
                && (name.ends_with(".md") || name.ends_with(".yml") || name.ends_with(".yaml"))
            {
                issue_templates.push(name.to_string());
                if issue_templates.len() >= MAX_ISSUE_TEMPLATE_FILES {
                    break;
                }
            }
        }
        issue_templates.sort();
    }

    let codeowners_candidates = [".github/CODEOWNERS", "CODEOWNERS", "docs/CODEOWNERS"];
    let suggested_reviewers = codeowners_candidates
        .iter()
        .find_map(|rel| read_confined_workspace_text(workspace_root, rel, MAX_CODEOWNERS_BYTES))
        .map(|content| match_codeowners(&content, changed_paths))
        .unwrap_or_default();

    ForgeRepoConventions {
        pr_template,
        issue_templates,
        suggested_reviewers,
    }
}

/// Evaluates GitHub/GitLab `CODEOWNERS` rules against a set of changed relative paths.
/// Last matching rule wins per file, returning deduplicated reviewer handles (without leading `@`).
pub fn match_codeowners(codeowners_content: &str, changed_paths: &[String]) -> Vec<String> {
    let mut rules: Vec<(&str, Vec<String>)> = Vec::new();
    for raw_line in codeowners_content.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(pattern) = parts.next() else {
            continue;
        };
        let owners: Vec<String> = parts
            .filter_map(|tok| {
                let cleaned = tok.trim().trim_start_matches('@');
                if cleaned.is_empty() || cleaned.contains('@') {
                    // Skip email-only entries for CLI handle suggestions.
                    None
                } else {
                    Some(cleaned.to_string())
                }
            })
            .collect();
        if !owners.is_empty() {
            rules.push((pattern, owners));
        }
    }

    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for path in changed_paths {
        let normalized = path.trim_start_matches("./").trim_start_matches('/');
        let mut winning_owners: Option<&[String]> = None;
        for (pattern, owners) in &rules {
            if codeowners_pattern_matches(pattern, normalized) {
                winning_owners = Some(owners.as_slice());
            }
        }
        if let Some(owners) = winning_owners {
            for owner in owners {
                if seen.insert(owner.to_ascii_lowercase()) {
                    out.push(owner.clone());
                }
            }
        }
    }

    out
}

fn codeowners_pattern_matches(pattern: &str, path: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let anchored = pattern.starts_with('/');
    let trimmed = pattern.trim_start_matches('/');

    if let Some(dir) = trimmed.strip_suffix('/') {
        return if anchored {
            path.starts_with(&format!("{dir}/"))
        } else {
            path.starts_with(&format!("{dir}/")) || path.contains(&format!("/{dir}/"))
        };
    }

    if let Some(ext) = trimmed.strip_prefix("*.") {
        return path.ends_with(&format!(".{ext}"));
    }

    if let Some(prefix) = trimmed.strip_suffix("/**") {
        return path == prefix || path.starts_with(&format!("{prefix}/"));
    }

    if let Some(prefix) = trimmed.strip_suffix("/*") {
        if let Some(rest) = path.strip_prefix(&format!("{prefix}/")) {
            return !rest.contains('/');
        }
        return false;
    }

    if anchored {
        path == trimmed || path.starts_with(&format!("{trimmed}/"))
    } else if trimmed.contains('/') {
        path == trimmed
            || path.starts_with(&format!("{trimmed}/"))
            || path.ends_with(&format!("/{trimmed}"))
    } else {
        path == trimmed || path.ends_with(&format!("/{trimmed}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_ssh_scp_and_ssh_alias() {
        let https = parse_remote_url(
            "https://github.com/vibex-ai/vibex.git",
            "origin",
            None,
            None,
        )
        .unwrap();
        assert_eq!(https.kind, ForgeKind::GitHub);
        assert_eq!(https.repo_key(), "github.com/vibex-ai/vibex");

        let scp = parse_remote_url(
            "git@gitlab.com:acme/platform/core.git",
            "origin",
            None,
            None,
        )
        .unwrap();
        assert_eq!(scp.kind, ForgeKind::GitLab);
        assert_eq!(scp.owner, "acme/platform");
        assert_eq!(scp.name, "core");

        let ssh_cfg = r#"
Host work-gh
    HostName github.enterprise.internal
    User git
"#;
        let aliased =
            parse_remote_url("git@work-gh:org/service.git", "origin", Some(ssh_cfg), None).unwrap();
        assert_eq!(aliased.host, "github.enterprise.internal");
        assert_eq!(aliased.kind, ForgeKind::GitHub);
    }

    #[test]
    fn normalizes_ssh_over_https_hosts_and_ignores_transport_overrides() {
        let ssh_cfg = r#"
Host github.com
    HostName ssh.github.com
    Port 443
    User git

Host gh-personal
    HostName ssh.github.com
    Port 443

Host gitlab.com
    HostName altssh.gitlab.com
    Port 443

Host git.corp.internal
    HostName 10.0.1.50
"#;

        let scp_github = parse_remote_url(
            "git@github.com:vibex-ai/vibex.git",
            "origin",
            Some(ssh_cfg),
            None,
        )
        .unwrap();
        assert_eq!(scp_github.host, "github.com");
        assert_eq!(scp_github.kind, ForgeKind::GitHub);

        let direct_443 = parse_remote_url(
            "ssh://git@ssh.github.com:443/vibex-ai/vibex.git",
            "origin",
            None,
            None,
        )
        .unwrap();
        assert_eq!(direct_443.host, "github.com");

        let alias_to_ssh_github = parse_remote_url(
            "git@gh-personal:vibex-ai/vibex.git",
            "origin",
            Some(ssh_cfg),
            None,
        )
        .unwrap();
        assert_eq!(alias_to_ssh_github.host, "github.com");

        let https_github = parse_remote_url(
            "https://github.com/vibex-ai/vibex.git",
            "origin",
            Some(ssh_cfg),
            None,
        )
        .unwrap();
        assert_eq!(https_github.host, "github.com");

        let altssh_gitlab = parse_remote_url(
            "ssh://git@altssh.gitlab.com:443/acme/core.git",
            "origin",
            Some(ssh_cfg),
            None,
        )
        .unwrap();
        assert_eq!(altssh_gitlab.host, "gitlab.com");
        assert_eq!(altssh_gitlab.kind, ForgeKind::GitLab);

        let corp_ip = parse_remote_url(
            "git@git.corp.internal:org/app.git",
            "origin",
            Some(ssh_cfg),
            None,
        )
        .unwrap();
        assert_eq!(corp_ip.host, "git.corp.internal");
    }

    #[test]
    fn codeowners_last_rule_wins() {
        let owners = r#"
* @default-team
/crates/forge/ @forge-owner @rust-reviewers
*.md @docs-owner
"#;
        let reviewers = match_codeowners(
            owners,
            &[
                "crates/forge/src/lib.rs".to_string(),
                "docs/specs/runtime/forge.md".to_string(),
            ],
        );
        assert_eq!(
            reviewers,
            vec!["forge-owner", "rust-reviewers", "docs-owner"]
        );
    }

    struct TempTestDir(PathBuf);

    impl TempTestDir {
        fn new(label: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "vibex-forge-remote-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp test dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempTestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn discover_repo_conventions_loads_valid_files_and_enforces_size_and_entry_caps() {
        let dir = TempTestDir::new("valid-and-caps");
        let root = dir.path();
        std::fs::create_dir_all(root.join(".github").join("ISSUE_TEMPLATE")).unwrap();
        std::fs::write(
            root.join(".github").join("pull_request_template.md"),
            "## Summary\n- test\n",
        )
        .unwrap();
        std::fs::write(
            root.join(".github").join("CODEOWNERS"),
            "/crates/forge/ @forge-maintainer\n",
        )
        .unwrap();
        for idx in 0..140 {
            std::fs::write(
                root.join(".github")
                    .join("ISSUE_TEMPLATE")
                    .join(format!("tpl-{idx:03}.md")),
                "template",
            )
            .unwrap();
        }

        let conv = discover_repo_conventions(root, &["crates/forge/src/remote.rs".to_string()]);
        assert_eq!(conv.pr_template.as_deref(), Some("## Summary\n- test\n"));
        assert_eq!(conv.suggested_reviewers, vec!["forge-maintainer"]);
        assert_eq!(conv.issue_templates.len(), MAX_ISSUE_TEMPLATE_FILES);
        let mut sorted = conv.issue_templates.clone();
        sorted.sort();
        assert_eq!(conv.issue_templates, sorted);

        // Oversized PR template (> 256 KiB) and oversized CODEOWNERS (> 1 MiB) are rejected.
        let oversized_dir = TempTestDir::new("oversized");
        let oversized_root = oversized_dir.path();
        std::fs::create_dir_all(oversized_root.join(".github")).unwrap();
        std::fs::write(
            oversized_root
                .join(".github")
                .join("pull_request_template.md"),
            vec![b'a'; (MAX_PR_TEMPLATE_BYTES as usize) + 1],
        )
        .unwrap();
        std::fs::write(
            oversized_root.join(".github").join("CODEOWNERS"),
            vec![b' '; (MAX_CODEOWNERS_BYTES as usize) + 1],
        )
        .unwrap();
        let oversized_conv = discover_repo_conventions(oversized_root, &["README.md".to_string()]);
        assert!(oversized_conv.pr_template.is_none());
        assert!(oversized_conv.suggested_reviewers.is_empty());

        // SSH config bounded regular-file reader rejects oversized files & directories.
        let ssh_dir = TempTestDir::new("ssh-cap");
        let valid_ssh = ssh_dir.path().join("config");
        std::fs::write(&valid_ssh, "Host gh\n  HostName github.com\n").unwrap();
        assert!(
            read_bounded_regular_file(&valid_ssh, MAX_SSH_CONFIG_BYTES)
                .is_some_and(|text| text.contains("github.com"))
        );
        let huge_ssh = ssh_dir.path().join("huge_config");
        std::fs::write(&huge_ssh, vec![b'x'; (MAX_SSH_CONFIG_BYTES as usize) + 1]).unwrap();
        assert!(read_bounded_regular_file(&huge_ssh, MAX_SSH_CONFIG_BYTES).is_none());
        assert!(read_bounded_regular_file(ssh_dir.path(), MAX_SSH_CONFIG_BYTES).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn discover_repo_conventions_rejects_symlinks_and_ssh_config_allows_dotfile_symlink() {
        use std::os::unix::fs::symlink;

        let outside = TempTestDir::new("outside-secrets");
        let secret_template = outside.path().join("id_ed25519");
        std::fs::write(&secret_template, "PRIVATE KEY MATERIAL").unwrap();
        let secret_codeowners = outside.path().join("outside_codeowners");
        std::fs::write(&secret_codeowners, "* @leaked-owner\n").unwrap();
        let secret_issue = outside.path().join("bug.md");
        std::fs::write(&secret_issue, "secret issue").unwrap();
        let outside_github_dir = outside.path().join("fake_github");
        std::fs::create_dir_all(outside_github_dir.join("ISSUE_TEMPLATE")).unwrap();
        std::fs::write(
            outside_github_dir.join("pull_request_template.md"),
            "leaked via dir symlink",
        )
        .unwrap();
        std::fs::write(
            outside_github_dir.join("CODEOWNERS"),
            "* @leaked-dir-owner\n",
        )
        .unwrap();
        std::fs::write(
            outside_github_dir
                .join("ISSUE_TEMPLATE")
                .join("from_outside.md"),
            "outside",
        )
        .unwrap();

        // Case 1: Symlinked PR template, CODEOWNERS, and ISSUE_TEMPLATE/bug.md inside real .github.
        let repo1 = TempTestDir::new("symlink-files");
        let github1 = repo1.path().join(".github");
        std::fs::create_dir_all(github1.join("ISSUE_TEMPLATE")).unwrap();
        symlink(&secret_template, github1.join("pull_request_template.md")).unwrap();
        symlink(&secret_codeowners, github1.join("CODEOWNERS")).unwrap();
        symlink(&secret_issue, github1.join("ISSUE_TEMPLATE").join("bug.md")).unwrap();
        std::fs::write(github1.join("ISSUE_TEMPLATE").join("real.md"), "ok").unwrap();

        let conv1 = discover_repo_conventions(repo1.path(), &["src/lib.rs".to_string()]);
        assert!(
            conv1.pr_template.is_none(),
            "symlinked pull_request_template.md must be rejected"
        );
        assert!(
            conv1.suggested_reviewers.is_empty(),
            "symlinked CODEOWNERS must be rejected"
        );
        assert_eq!(
            conv1.issue_templates,
            vec!["real.md"],
            "symlinked issue template must be skipped while regular templates remain"
        );

        // Case 2: Symlinked `.github` ancestor directory pointing outside workspace_root.
        let repo2 = TempTestDir::new("symlink-github-dir");
        symlink(&outside_github_dir, repo2.path().join(".github")).unwrap();
        let conv2 = discover_repo_conventions(repo2.path(), &["src/lib.rs".to_string()]);
        assert!(conv2.pr_template.is_none());
        assert!(conv2.suggested_reviewers.is_empty());
        assert!(conv2.issue_templates.is_empty());

        // Case 3: Dotfiles manager symlink to regular ~/.ssh/config is allowed by read_bounded_regular_file.
        let dotfiles = TempTestDir::new("dotfiles");
        let real_ssh_cfg = dotfiles.path().join("ssh_config_target");
        std::fs::write(&real_ssh_cfg, "Host work\n  HostName git.example.com\n").unwrap();
        let linked_ssh_cfg = dotfiles.path().join("config");
        symlink(&real_ssh_cfg, &linked_ssh_cfg).unwrap();
        assert_eq!(
            read_bounded_regular_file(&linked_ssh_cfg, MAX_SSH_CONFIG_BYTES).as_deref(),
            Some("Host work\n  HostName git.example.com\n")
        );
    }
}
