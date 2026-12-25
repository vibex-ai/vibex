//! Cross-platform RFC 8089 `file:` URI decoding helpers.
//!
//! Normalizes `file:` URIs into local filesystem path strings / [`PathBuf`]s
//! consistently regardless of the host operating system:
//!
//! - Percent-decodes UTF-8 segments (spaces `%20`, CJK `%E4%B8%AD%E6%96%87`,
//!   encoded colons `%3A`, encoded `#` / `?` as `%23` / `%3F`).
//! - Strips `?query` and `#fragment` (e.g. `#L10-L20`) before percent-decoding.
//! - Accepts empty authority (`file:///...`), `localhost` authority
//!   (`file://localhost/...`, case-insensitive), and single-slash minimal local
//!   forms (`file:/...`).
//! - Normalizes Windows drive paths across all hosts:
//!   `file:///C:/Users/...`, `file:///c%3A/Users/...`, `file://localhost/C:/...`,
//!   and legacy 2-slash `file://C:/Users/...` or `file://C:\Users\...` all decode
//!   without a bogus leading `/`.
//! - Normalizes non-localhost authorities (`file://server/share/...` and 4-slash
//!   RFC 8089 Appendix E.3.2 `file:////server/share/...`) into Windows UNC paths
//!   (`\\server\share\...`).
//! - Rejects URIs containing NUL bytes (`\0` / `%00`) or empty/malformed
//!   authorities without a path.

use std::path::PathBuf;

use percent_encoding::percent_decode_str;

/// Returns `true` when `input` starts with an RFC 8089 `file:` URI prefix
/// (`file://...`, `file:/...`, or `file:<drive>:/...`, ASCII case-insensitive).
pub fn is_file_uri(input: &str) -> bool {
    let trimmed = input.trim();
    let Some(prefix) = trimmed.get(..5) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case("file:") {
        return false;
    }
    let rest = &trimmed[5..];
    rest.starts_with("//") || rest.starts_with('/') || starts_with_windows_drive_raw(rest)
}

/// Decodes an RFC 8089 `file:` URI into a local filesystem path string.
///
/// Returns `None` if `uri` is not a `file:` URI, has no path component,
/// contains an embedded NUL byte, or names a remote host without a share/path.
pub fn local_path_string_from_file_uri(uri: &str) -> Option<String> {
    let trimmed = uri.trim();
    let prefix = trimmed.get(..5)?;
    if !prefix.eq_ignore_ascii_case("file:") {
        return None;
    }
    let after_scheme = &trimmed[5..];
    let without_query_frag = after_scheme
        .split(['?', '#'])
        .next()
        .unwrap_or(after_scheme);

    if let Some(after_slashes) = without_query_frag.strip_prefix("//") {
        if after_slashes.is_empty() {
            return None;
        }
        // RFC 8089 Appendix E.3.2 4-slash UNC (`file:////server/share/...`)
        // or `format!("file://{}", r"\\server\share\...")`.
        if let Some(unc_tail) = after_slashes
            .strip_prefix("//")
            .or_else(|| after_slashes.strip_prefix("\\\\"))
        {
            return decode_unc_tail(unc_tail);
        }
        // Standard empty-authority local form: `file:///path/...` or `file:///C:/...`.
        if after_slashes.starts_with('/') {
            return decode_local_path_component(after_slashes);
        }
        // Authority present (`localhost`, Windows drive `C:`, or UNC host `server`).
        let sep_idx = after_slashes.find(['/', '\\'])?;
        let authority = &after_slashes[..sep_idx];
        let raw_path = &after_slashes[sep_idx..];
        if authority.is_empty() {
            return None;
        }
        if authority.eq_ignore_ascii_case("localhost") {
            return decode_local_path_component(raw_path);
        }
        let decoded_authority = percent_decode_str(authority).decode_utf8_lossy();
        if is_windows_drive_spec(&decoded_authority) {
            let decoded_path = percent_decode_str(raw_path).decode_utf8_lossy();
            if decoded_path.contains('\0') {
                return None;
            }
            return Some(format!("{decoded_authority}{decoded_path}"));
        }
        return decode_unc_authority_and_path(authority, raw_path);
    }

    // RFC 8089 §2 minimal local form: `file:/path/...` or `file:/C:/...`.
    if without_query_frag.starts_with('/') {
        return decode_local_path_component(without_query_frag);
    }

    // RFC 8089 Appendix E.2 drive-letter form: `file:C:/path/...`.
    if starts_with_windows_drive_raw(without_query_frag) {
        let decoded = percent_decode_str(without_query_frag).decode_utf8_lossy();
        if decoded.contains('\0') {
            return None;
        }
        return Some(decoded.into_owned());
    }

    None
}

/// Decodes an RFC 8089 `file:` URI into a [`PathBuf`].
///
/// Returns `None` if `uri` is not a valid `file:` URI.
pub fn local_path_from_file_uri(uri: &str) -> Option<PathBuf> {
    local_path_string_from_file_uri(uri).map(PathBuf::from)
}

/// Decodes `raw` if it is a `file:` URI, or returns `raw.trim()` unchanged as a
/// [`String`] for plain/relative paths or other inputs.
pub fn decode_file_uri_or_str(raw: &str) -> String {
    let trimmed = raw.trim();
    local_path_string_from_file_uri(trimmed).unwrap_or_else(|| trimmed.to_string())
}

/// Decodes `raw` if it is a `file:` URI, or returns `PathBuf::from(raw.trim())`
/// for plain/relative filesystem paths or other inputs.
pub fn decode_file_uri_or_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    local_path_from_file_uri(trimmed).unwrap_or_else(|| PathBuf::from(trimmed))
}

fn decode_local_path_component(raw_path: &str) -> Option<String> {
    let decoded = percent_decode_str(raw_path).decode_utf8_lossy();
    if decoded.is_empty() || decoded.contains('\0') {
        return None;
    }
    if is_leading_slash_windows_drive(&decoded) {
        Some(decoded[1..].to_string())
    } else {
        Some(decoded.into_owned())
    }
}

fn decode_unc_tail(unc_tail: &str) -> Option<String> {
    let trimmed = unc_tail.trim_start_matches(['/', '\\']);
    let sep_idx = trimmed.find(['/', '\\'])?;
    let host = &trimmed[..sep_idx];
    let raw_path = &trimmed[sep_idx..];
    decode_unc_authority_and_path(host, raw_path)
}

fn decode_unc_authority_and_path(authority: &str, raw_path: &str) -> Option<String> {
    let decoded_host = percent_decode_str(authority).decode_utf8_lossy();
    if decoded_host.is_empty()
        || decoded_host.contains(['\0', '/', '\\'])
        || decoded_host.eq_ignore_ascii_case("localhost")
    {
        return None;
    }
    let decoded_path = percent_decode_str(raw_path).decode_utf8_lossy();
    if decoded_path.contains('\0') {
        return None;
    }
    let share_and_rest = decoded_path.trim_start_matches(['/', '\\']);
    if share_and_rest.is_empty() {
        return None;
    }
    let normalized_rest = share_and_rest.replace('/', "\\");
    Some(format!(r"\\{decoded_host}\{normalized_rest}"))
}

fn is_windows_drive_spec(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn is_leading_slash_windows_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && (bytes[0] == b'/' || bytes[0] == b'\\')
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/' || bytes[3] == b'\\')
}

fn starts_with_windows_drive_raw(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
    {
        return true;
    }
    // Percent-encoded colon (`c%3A/...` or `C%3a\...`).
    bytes.len() >= 5
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b'%'
        && bytes[2] == b'3'
        && bytes[3].eq_ignore_ascii_case(&b'a')
        && (bytes[4] == b'/' || bytes[4] == b'\\')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_posix_paths_with_spaces_cjk_and_percent_escapes() {
        assert_eq!(
            local_path_from_file_uri("file:///Users/alice/My%20Docs/%E4%B8%AD%E6%96%87.png"),
            Some(PathBuf::from("/Users/alice/My Docs/中文.png"))
        );
        assert_eq!(
            local_path_from_file_uri("file:///tmp/100%25%20ready%231%3F.txt"),
            Some(PathBuf::from("/tmp/100% ready#1?.txt"))
        );
        assert_eq!(
            local_path_from_file_uri("FILE:///var/tmp/hello%20world.md"),
            Some(PathBuf::from("/var/tmp/hello world.md"))
        );
        assert_eq!(
            local_path_from_file_uri("file:/Users/alice/My%20File.txt"),
            Some(PathBuf::from("/Users/alice/My File.txt"))
        );
    }

    #[test]
    fn strips_localhost_authority_case_insensitively() {
        assert_eq!(
            local_path_from_file_uri(
                "file://localhost/Users/alice/My%20Notes/%E6%96%87%E6%A1%A3.md"
            ),
            Some(PathBuf::from("/Users/alice/My Notes/文档.md"))
        );
        assert_eq!(
            local_path_from_file_uri("file://LOCALHOST/tmp/shot%201.png"),
            Some(PathBuf::from("/tmp/shot 1.png"))
        );
        assert_eq!(
            local_path_from_file_uri("file://localhost/C:/Users/Alice/notes%201.txt"),
            Some(PathBuf::from("C:/Users/Alice/notes 1.txt"))
        );
    }

    #[test]
    fn normalizes_windows_drive_paths_regardless_of_host_os() {
        assert_eq!(
            local_path_from_file_uri("file:///C:/Users/Alice/My%20Docs/%E6%B5%8B%E8%AF%95.md"),
            Some(PathBuf::from("C:/Users/Alice/My Docs/测试.md"))
        );
        assert_eq!(
            local_path_from_file_uri("file:///c%3A/Users/Alice/file%201.rs"),
            Some(PathBuf::from("c:/Users/Alice/file 1.rs"))
        );
        assert_eq!(
            local_path_from_file_uri("file://C:/Users/Alice/report.rs"),
            Some(PathBuf::from("C:/Users/Alice/report.rs"))
        );
        assert_eq!(
            local_path_from_file_uri(r"file://C:\Users\Alice\My Docs\shot.png"),
            Some(PathBuf::from(r"C:\Users\Alice\My Docs\shot.png"))
        );
        assert_eq!(
            local_path_from_file_uri("file:/D:/work/app.rs"),
            Some(PathBuf::from("D:/work/app.rs"))
        );
        assert_eq!(
            local_path_from_file_uri("file:E:/work/app.rs"),
            Some(PathBuf::from("E:/work/app.rs"))
        );
    }

    #[test]
    fn normalizes_unc_paths_regardless_of_host_os() {
        assert_eq!(
            local_path_from_file_uri("file://server/share/My%20Docs/%E6%96%87%E6%A1%A3.pdf"),
            Some(PathBuf::from(r"\\server\share\My Docs\文档.pdf"))
        );
        assert_eq!(
            local_path_from_file_uri("file://server/share"),
            Some(PathBuf::from(r"\\server\share"))
        );
        assert_eq!(
            local_path_from_file_uri("file:////files.local/team/build%20log.txt"),
            Some(PathBuf::from(r"\\files.local\team\build log.txt"))
        );
        assert_eq!(
            local_path_from_file_uri(r"file://\\nas\media\pic.png"),
            Some(PathBuf::from(r"\\nas\media\pic.png"))
        );
    }

    #[test]
    fn strips_query_and_line_fragments_before_decoding() {
        assert_eq!(
            local_path_string_from_file_uri("file:///repo/src/my%20file.rs#L10-L20"),
            Some("/repo/src/my file.rs".to_string())
        );
        assert_eq!(
            local_path_string_from_file_uri(
                "file:///C:/Users/Alice/%E6%B5%8B%E8%AF%95.md?raw=1#L42"
            ),
            Some("C:/Users/Alice/测试.md".to_string())
        );
        // Encoded `#` stays in the filename while the real fragment is stripped.
        assert_eq!(
            local_path_string_from_file_uri("file:///repo/issue%2342.md#L7"),
            Some("/repo/issue#42.md".to_string())
        );
    }

    #[test]
    fn rejects_non_file_uris_malformed_uris_and_nul_bytes() {
        for invalid in [
            "",
            "https://example.com/a.png",
            "data:image/png;base64,AAAA",
            "vibex://file/src/lib.rs",
            "/Users/alice/plain.png",
            "relative/path.txt",
            "file://",
            "file:",
            "file:relative.txt",
            "file://server",
            "file://server/",
            "file:///tmp/evil%00.png",
            "file://server/share/a%00b.txt",
        ] {
            assert_eq!(
                local_path_from_file_uri(invalid),
                None,
                "expected None for `{invalid}`"
            );
        }
    }

    #[test]
    fn decode_file_uri_or_path_preserves_plain_and_relative_paths() {
        assert_eq!(
            decode_file_uri_or_path("file:///tmp/my%20plugin/%E6%8F%92%E4%BB%B6"),
            PathBuf::from("/tmp/my plugin/插件")
        );
        assert_eq!(
            decode_file_uri_or_path("./local-plugin"),
            PathBuf::from("./local-plugin")
        );
        assert_eq!(
            decode_file_uri_or_path("/Users/alice/my #1 plugin"),
            PathBuf::from("/Users/alice/my #1 plugin")
        );
        assert_eq!(decode_file_uri_or_str("  docs/guide.md  "), "docs/guide.md");
    }

    #[test]
    fn is_file_uri_matches_rfc_8089_forms() {
        assert!(is_file_uri("file:///tmp/a.txt"));
        assert!(is_file_uri("FILE://localhost/tmp/a.txt"));
        assert!(is_file_uri("file://C:/Users/a.txt"));
        assert!(is_file_uri("file:/tmp/a.txt"));
        assert!(is_file_uri("file:C:/Users/a.txt"));
        assert!(is_file_uri("file://"));
        assert!(!is_file_uri("file:notes.txt"));
        assert!(!is_file_uri("https://example.com"));
        assert!(!is_file_uri("/tmp/a.txt"));
    }
}
