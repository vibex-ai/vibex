use std::cmp::Ordering;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Maximum number of recent releases embedded into the binary.
const MAX_RETAINED_RELEASES: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreIdentifier {
    Numeric(u64),
    Alpha(String),
}

impl Ord for PreIdentifier {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::Alpha(_)) => Ordering::Less,
            (Self::Alpha(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdentifier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SimpleSemVer {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<PreIdentifier>,
}

impl SimpleSemVer {
    fn parse(raw: &str) -> Result<Self, String> {
        if raw.contains('+') {
            return Err(format!(
                "what's new filename version `{raw}` must not contain build metadata"
            ));
        }
        let (core, pre_part) = match raw.split_once('-') {
            Some((core, pre)) => {
                if pre.is_empty() {
                    return Err(format!("invalid prerelease in version `{raw}`"));
                }
                (core, Some(pre))
            }
            None => (raw, None),
        };
        let mut core_parts = core.split('.');
        let major = parse_numeric_part(core_parts.next(), raw)?;
        let minor = parse_numeric_part(core_parts.next(), raw)?;
        let patch = parse_numeric_part(core_parts.next(), raw)?;
        if core_parts.next().is_some() {
            return Err(format!("expected major.minor.patch in version `{raw}`"));
        }

        let mut pre = Vec::new();
        if let Some(pre_str) = pre_part {
            for ident in pre_str.split('.') {
                if ident.is_empty()
                    || !ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Err(format!(
                        "invalid prerelease identifier `{ident}` in version `{raw}`"
                    ));
                }
                if ident.bytes().all(|b| b.is_ascii_digit()) {
                    if ident.len() > 1 && ident.starts_with('0') {
                        return Err(format!(
                            "leading zero in numeric prerelease identifier `{ident}` in `{raw}`"
                        ));
                    }
                    let value = ident
                        .parse::<u64>()
                        .map_err(|_| format!("numeric prerelease overflow in `{raw}`"))?;
                    pre.push(PreIdentifier::Numeric(value));
                } else {
                    pre.push(PreIdentifier::Alpha(ident.to_string()));
                }
            }
        }

        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

fn parse_numeric_part(part: Option<&str>, raw: &str) -> Result<u64, String> {
    let part = part.ok_or_else(|| format!("incomplete SemVer `{raw}`"))?;
    if part.is_empty()
        || !part.bytes().all(|b| b.is_ascii_digit())
        || (part.len() > 1 && part.starts_with('0'))
    {
        return Err(format!(
            "invalid numeric SemVer component `{part}` in `{raw}`"
        ));
    }
    part.parse::<u64>()
        .map_err(|_| format!("SemVer component overflow `{part}` in `{raw}`"))
}

impl Ord for SimpleSemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for SimpleSemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn collect_whats_new_files(dir: &Path) -> Vec<(SimpleSemVer, String, String)> {
    if !dir.exists() {
        return Vec::new();
    }

    let mut entries = Vec::new();
    let read_dir =
        fs::read_dir(dir).unwrap_or_else(|err| panic!("failed to read {}: {err}", dir.display()));

    for item in read_dir {
        let item = item.unwrap_or_else(|err| panic!("failed to inspect {}: {err}", dir.display()));
        let path = item.path();
        if !path.is_file() {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Some(version_stem) = file_name.strip_suffix(".json") else {
            continue;
        };
        println!("cargo:rerun-if-changed=whats-new/{file_name}");

        let semver = SimpleSemVer::parse(version_stem)
            .unwrap_or_else(|err| panic!("invalid whats-new file `{file_name}`: {err}"));

        let content = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read `{}`: {err}", path.display()));
        let trimmed = content.trim();
        if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
            panic!("whats-new file `{file_name}` must contain a JSON object");
        }
        if !trimmed.contains("\"version\"") || !trimmed.contains(version_stem) {
            panic!("whats-new file `{file_name}` must declare matching version \"{version_stem}\"");
        }

        entries.push((semver, version_stem.to_string(), file_name.to_string()));
    }

    // Sort newest SemVer first; ties are impossible for canonical SemVer filenames.
    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for pair in entries.windows(2) {
        if pair[0].0 == pair[1].0 {
            panic!(
                "duplicate SemVer in whats-new catalog: `{}` and `{}`",
                pair[0].2, pair[1].2
            );
        }
    }
    entries.truncate(MAX_RETAINED_RELEASES);
    entries
}

fn main() {
    println!("cargo:rerun-if-changed=whats-new");
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let whats_new_dir = manifest_dir.join("whats-new");

    let entries = collect_whats_new_files(&whats_new_dir);

    let mut generated = String::from(
        "// Auto-generated by crates/vibex-ui/build.rs. Do not edit by hand.\n\
         pub(crate) const BUNDLED_WHATS_NEW_FILES: &[(&str, &str)] = &[\n",
    );
    for (_, version, file_name) in entries {
        generated.push_str(&format!(
            "    ({version:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/whats-new/{file_name}\"))),\n"
        ));
    }
    generated.push_str("];\n");

    let out_path = out_dir.join("bundled_whats_new.rs");
    fs::write(&out_path, generated)
        .unwrap_or_else(|err| panic!("failed to write {}: {err}", out_path.display()));
}
