use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use betteroffice_fonts::{
    BundledFonts, FontError, FontFaceHandle, FontLoading, FontPack, FontProvider, FontSource,
    FontSubstitution, LastResortOffice, OpenOptions, SubstitutionReason,
};
use vibex_core::{OfficeFontSubstitution, OfficeFontSubstitutionReason};

const MAX_FONT_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SCANNED_FONT_FILES: usize = 512;

#[derive(Debug, Clone)]
pub struct OfficeFontConfig {
    pub vibex_home: Option<PathBuf>,
    pub extra_font_dirs: Vec<PathBuf>,
    pub enable_system_fonts: bool,
}

impl Default for OfficeFontConfig {
    fn default() -> Self {
        let vibex_home = std::env::var_os("VIBEX_HOME")
            .filter(|val| !val.is_empty())
            .map(PathBuf::from);
        Self {
            vibex_home,
            extra_font_dirs: discover_bundled_asset_font_dirs(),
            enable_system_fonts: true,
        }
    }
}

#[derive(Debug, Clone)]
struct IndexedFontFile {
    family: String,
    bold: bool,
    italic: bool,
    path: PathBuf,
    is_cjk_capable: bool,
}

/// Four-tier font resolver for `betteroffice-*` engines:
/// 1. Embedded fonts inside the OOXML package (loaded by each engine on open).
/// 2. Managed external font packs under `<VIBEX_HOME>/fonts/office/{latin,intl,cjk}/`.
/// 3. Reviewed Vibex bundled font files (`IBM Plex Sans`, `Lilex`, `WenQuanYi Micro Hei`)
///    and read-only host OS font directories.
/// 4. Engine metric backstop with explicit `OfficeFontSubstitution` disclosure.
pub struct HybridFontProvider {
    external_packs: Option<BundledFonts>,
    indexed_by_family: HashMap<String, Vec<IndexedFontFile>>,
    cjk_fallback: Option<IndexedFontFile>,
    sans_fallback: Option<IndexedFontFile>,
}

impl HybridFontProvider {
    pub fn new(config: &OfficeFontConfig) -> Self {
        let external_packs = load_external_packs(config.vibex_home.as_deref());
        let mut scan_dirs = config.extra_font_dirs.clone();
        if config.enable_system_fonts {
            scan_dirs.extend(system_font_directories());
        }

        let mut indexed_by_family: HashMap<String, Vec<IndexedFontFile>> = HashMap::new();
        let mut cjk_fallback: Option<IndexedFontFile> = None;
        let mut sans_fallback: Option<IndexedFontFile> = None;
        let mut scanned = 0usize;

        for dir in scan_dirs {
            scan_font_dir(
                &dir,
                0,
                &mut scanned,
                &mut indexed_by_family,
                &mut cjk_fallback,
                &mut sans_fallback,
            );
            if scanned >= MAX_SCANNED_FONT_FILES {
                break;
            }
        }

        Self {
            external_packs,
            indexed_by_family,
            cjk_fallback,
            sans_fallback,
        }
    }

    pub fn shared_default() -> Option<Arc<Self>> {
        static SHARED: OnceLock<Option<Arc<HybridFontProvider>>> = OnceLock::new();
        SHARED
            .get_or_init(|| {
                let provider = HybridFontProvider::new(&OfficeFontConfig::default());
                provider.has_usable_fallback().then(|| Arc::new(provider))
            })
            .clone()
    }

    pub fn has_usable_fallback(&self) -> bool {
        self.external_packs.is_some() || self.sans_fallback.is_some() || self.cjk_fallback.is_some()
    }

    pub fn open_options_for_config(config: &OfficeFontConfig) -> OpenOptions {
        let provider = Self::new(config);
        if provider.has_usable_fallback() {
            OpenOptions {
                font_source: FontSource::Provider(Arc::new(provider)),
                font_loading: FontLoading::OnDemand,
                fonts: Vec::new(),
            }
        } else {
            OpenOptions {
                font_source: FontSource::Backstop,
                font_loading: FontLoading::OnDemand,
                fonts: Vec::new(),
            }
        }
    }

    pub fn default_open_options() -> OpenOptions {
        match Self::shared_default() {
            Some(provider) => OpenOptions {
                font_source: FontSource::Provider(provider),
                font_loading: FontLoading::OnDemand,
                fonts: Vec::new(),
            },
            None => OpenOptions {
                font_source: FontSource::Backstop,
                font_loading: FontLoading::OnDemand,
                fonts: Vec::new(),
            },
        }
    }

    fn resolve_indexed_family(
        &self,
        family: &str,
        bold: bool,
        italic: bool,
    ) -> Option<FontFaceHandle> {
        let key = normalize_family_key(family);
        let candidates = self.indexed_by_family.get(&key)?;
        let chosen = candidates
            .iter()
            .find(|f| f.bold == bold && f.italic == italic)
            .or_else(|| candidates.iter().find(|f| f.bold == bold))
            .or_else(|| candidates.first())?;
        Some(handle_for_indexed_file(chosen))
    }

    fn fallback_indexed(&self, prefer_cjk: bool) -> Option<FontFaceHandle> {
        let chosen = if prefer_cjk {
            self.cjk_fallback.as_ref().or(self.sans_fallback.as_ref())
        } else {
            self.sans_fallback.as_ref().or(self.cjk_fallback.as_ref())
        }?;
        Some(handle_for_indexed_file(chosen))
    }
}

impl FontProvider for HybridFontProvider {
    fn resolve_family(&self, family: &str, bold: bool, italic: bool) -> Option<FontFaceHandle> {
        if let Some(packs) = &self.external_packs
            && let Some(face) = packs.resolve_family(family, bold, italic)
        {
            return Some(face);
        }
        self.resolve_indexed_family(family, bold, italic)
    }

    fn resolve_script_fallback(
        &self,
        script: &str,
        bold: bool,
        italic: bool,
    ) -> Option<FontFaceHandle> {
        if let Some(packs) = &self.external_packs
            && let Some(face) = packs.resolve_script_fallback(script, bold, italic)
        {
            return Some(face);
        }
        let lower = script.to_ascii_lowercase();
        let is_cjk = matches!(
            lower.as_str(),
            "han" | "hans" | "hant" | "hani" | "kana" | "hira" | "kata" | "hang" | "bopo" | "cjk"
        );
        if is_cjk {
            self.cjk_fallback.as_ref().map(handle_for_indexed_file)
        } else {
            self.sans_fallback.as_ref().map(handle_for_indexed_file)
        }
    }

    fn resolve_glyph_fallback(
        &self,
        family: &str,
        bold: bool,
        italic: bool,
        office: LastResortOffice,
    ) -> Option<FontFaceHandle> {
        if let Some(packs) = &self.external_packs
            && let Some(face) = packs.resolve_glyph_fallback(family, bold, italic, office)
        {
            return Some(face);
        }
        self.cjk_fallback
            .as_ref()
            .or(self.sans_fallback.as_ref())
            .map(handle_for_indexed_file)
    }

    fn resolve_last_resort(
        &self,
        family: &str,
        bold: bool,
        italic: bool,
        office: LastResortOffice,
    ) -> FontFaceHandle {
        if let Some(packs) = &self.external_packs {
            return packs.resolve_last_resort(family, bold, italic, office);
        }
        let prefer_cjk = looks_like_cjk_family_name(family);
        if let Some(mut handle) = self.fallback_indexed(prefer_cjk) {
            handle.only_if_primary_fails = true;
            return handle;
        }
        FontFaceHandle::new("sans-serif", bold, italic, || {
            Err(FontError::InvalidFontOptions(
                "no external or host fallback font face available".to_owned(),
            ))
        })
    }
}

pub fn map_font_substitutions(items: &[FontSubstitution]) -> Vec<OfficeFontSubstitution> {
    items
        .iter()
        .map(|sub| OfficeFontSubstitution {
            requested: sub.requested.clone(),
            used: sub.used.clone(),
            reason: match sub.reason {
                SubstitutionReason::MetricCompatible => {
                    OfficeFontSubstitutionReason::MetricCompatible
                }
                SubstitutionReason::Fallback => OfficeFontSubstitutionReason::Fallback,
            },
            runs: sub.runs,
        })
        .collect()
}

fn handle_for_indexed_file(indexed: &IndexedFontFile) -> FontFaceHandle {
    let path = indexed.path.clone();
    FontFaceHandle::new(
        indexed.family.clone(),
        indexed.bold,
        indexed.italic,
        move || load_sfnt_font_bytes(&path),
    )
}

fn load_sfnt_font_bytes(path: &Path) -> Result<Vec<u8>, FontError> {
    let meta = std::fs::metadata(path).map_err(|source| FontError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_FONT_FILE_BYTES {
        return Err(FontError::InvalidFontData(
            "font file is empty or exceeds 32 MiB".to_owned(),
        ));
    }
    let bytes = std::fs::read(path).map_err(|source| FontError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if bytes.starts_with(b"ttcf") {
        extract_first_sfnt_from_ttc(&bytes)
            .ok_or_else(|| FontError::InvalidFontData("malformed TrueType collection".to_owned()))
    } else {
        Ok(bytes)
    }
}

/// Extracts face 0 from a TrueType Collection (`ttcf`) into a standalone SFNT
/// font buffer with adjusted table offsets so single-face font parsers can
/// register `.ttc` files such as `wqy-microhei.ttc`.
pub fn extract_first_sfnt_from_ttc(ttc: &[u8]) -> Option<Vec<u8>> {
    if ttc.len() < 16 || &ttc[0..4] != b"ttcf" {
        return None;
    }
    let num_fonts = u32::from_be_bytes(ttc.get(8..12)?.try_into().ok()?) as usize;
    if num_fonts == 0 {
        return None;
    }
    let face0_offset = u32::from_be_bytes(ttc.get(12..16)?.try_into().ok()?) as usize;
    let face_header = ttc.get(face0_offset..face0_offset.checked_add(12)?)?;
    let num_tables = u16::from_be_bytes(face_header[4..6].try_into().ok()?) as usize;
    if num_tables == 0 || num_tables > 256 {
        return None;
    }

    let records_start = face0_offset.checked_add(12)?;
    let records_len = num_tables.checked_mul(16)?;
    let records_bytes = ttc.get(records_start..records_start.checked_add(records_len)?)?;

    let header_and_dir_len = 12usize.checked_add(records_len)?;
    let mut total_size = header_and_dir_len;
    let mut tables = Vec::with_capacity(num_tables);

    for idx in 0..num_tables {
        let rec = &records_bytes[idx * 16..(idx + 1) * 16];
        let tag = &rec[0..4];
        let checksum = &rec[4..8];
        let src_offset = u32::from_be_bytes(rec[8..12].try_into().ok()?) as usize;
        let length = u32::from_be_bytes(rec[12..16].try_into().ok()?) as usize;
        let data = ttc.get(src_offset..src_offset.checked_add(length)?)?;
        let padded_len = (length.checked_add(3)?) & !3;
        let dst_offset = u32::try_from(total_size).ok()?;
        total_size = total_size.checked_add(padded_len)?;
        if total_size > MAX_FONT_FILE_BYTES as usize {
            return None;
        }
        tables.push((tag, checksum, dst_offset, length as u32, data, padded_len));
    }

    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(face_header);
    for (tag, checksum, dst_offset, length, _, _) in &tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(checksum);
        out.extend_from_slice(&dst_offset.to_be_bytes());
        out.extend_from_slice(&length.to_be_bytes());
    }
    for (_, _, _, _, data, padded_len) in &tables {
        out.extend_from_slice(data);
        let pad = padded_len - data.len();
        if pad > 0 {
            out.extend(std::iter::repeat_n(0u8, pad));
        }
    }
    Some(out)
}

fn load_external_packs(vibex_home: Option<&Path>) -> Option<BundledFonts> {
    let base = vibex_home?.join("fonts").join("office");
    if !base.is_dir() {
        return None;
    }
    let mut dirs = Vec::new();
    for pack in [FontPack::Latin, FontPack::Intl, FontPack::Cjk] {
        let candidate = base.join(pack.as_str());
        if candidate.join("manifest.json").is_file() {
            dirs.push((pack, candidate));
        }
    }
    if dirs.is_empty() {
        return None;
    }
    let fonts = BundledFonts::from_pack_directories(dirs).ok()?;
    (fonts.pack_diagnostics().len() < 3).then_some(fonts)
}

fn discover_bundled_asset_font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let adjacent = parent.join("assets").join("fonts");
        if adjacent.is_dir() {
            dirs.push(adjacent);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let workspace_assets = cwd
            .join("apps")
            .join("desktop")
            .join("assets")
            .join("fonts");
        if workspace_assets.is_dir() {
            dirs.push(workspace_assets);
        }
    }
    dirs
}

fn system_font_directories() -> Vec<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
        ]
    }
    #[cfg(target_os = "macos")]
    {
        vec![
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/Library/Fonts"),
        ]
    }
    #[cfg(target_os = "windows")]
    {
        vec![PathBuf::from(r"C:\Windows\Fonts")]
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Vec::new()
    }
}

fn scan_font_dir(
    dir: &Path,
    depth: usize,
    scanned: &mut usize,
    indexed: &mut HashMap<String, Vec<IndexedFontFile>>,
    cjk_fallback: &mut Option<IndexedFontFile>,
    sans_fallback: &mut Option<IndexedFontFile>,
) {
    if depth > 4 || *scanned >= MAX_SCANNED_FONT_FILES || !dir.is_dir() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *scanned >= MAX_SCANNED_FONT_FILES {
            break;
        }
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            scan_font_dir(
                &path,
                depth + 1,
                scanned,
                indexed,
                cjk_fallback,
                sans_fallback,
            );
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        *scanned += 1;

        let (family, bold, italic, is_cjk, is_preferred_sans) = classify_font_stem(stem);
        let record = IndexedFontFile {
            family: family.clone(),
            bold,
            italic,
            path,
            is_cjk_capable: is_cjk,
        };

        if record.is_cjk_capable && !bold && !italic && cjk_fallback.is_none() {
            *cjk_fallback = Some(record.clone());
        }
        if is_preferred_sans && !bold && !italic && sans_fallback.is_none() {
            *sans_fallback = Some(record.clone());
        }

        indexed
            .entry(normalize_family_key(&family))
            .or_default()
            .push(record);
    }
}

fn classify_font_stem(stem: &str) -> (String, bool, bool, bool, bool) {
    let lower = stem.to_ascii_lowercase();
    let bold = lower.contains("bold") || lower.contains("semibold") || lower.contains("-bd");
    let italic = lower.contains("italic") || lower.contains("oblique");

    if lower.contains("wqy-microhei") || lower.contains("wenquanyi") {
        return ("WenQuanYi Micro Hei".to_owned(), bold, italic, true, false);
    }
    if lower.contains("notosanscjk") || lower.contains("noto sans cjk") {
        return ("Noto Sans CJK SC".to_owned(), bold, italic, true, false);
    }
    if lower.contains("ibmplexsans") {
        return ("IBM Plex Sans".to_owned(), bold, italic, false, true);
    }
    if lower.contains("liberationsans") {
        return ("Liberation Sans".to_owned(), bold, italic, false, true);
    }
    if lower.contains("carlito") {
        return ("Carlito".to_owned(), bold, italic, false, true);
    }
    if lower.contains("dejavusans") && !lower.contains("mono") {
        return ("DejaVu Sans".to_owned(), bold, italic, false, true);
    }
    if lower.starts_with("lilex") {
        return ("Lilex".to_owned(), bold, italic, false, false);
    }

    let family_base = stem.split('-').next().unwrap_or(stem).replace('_', " ");
    let is_cjk = looks_like_cjk_family_name(&family_base);
    (family_base, bold, italic, is_cjk, false)
}

fn normalize_family_key(family: &str) -> String {
    family
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-' && *ch != '_')
        .flat_map(char::to_lowercase)
        .collect()
}

fn looks_like_cjk_family_name(family: &str) -> bool {
    let lower = family.to_ascii_lowercase();
    [
        "simsun",
        "simhei",
        "yahei",
        "dengxian",
        "pingfang",
        "hiragino",
        "meiryo",
        "yu gothic",
        "malgun",
        "wenquanyi",
        "cjk",
        "songti",
        "kaiti",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}
