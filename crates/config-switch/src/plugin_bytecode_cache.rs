//! Host-local, HMAC-authenticated AOT QuickJS bytecode cache for Layer 2
//! plugin JS bundles (`ui/bundle.js`).
//!
//! Architecture invariants:
//! - Distributable `.vbxpkg` archives ALWAYS ship UTF-8 ESM JS source
//!   (`ui/bundle.js`) and NEVER raw `.nshc` bytecode.
//! - The host compiles verified JS source + injected `@vibex/api` / `@vibex/ui`
//!   virtual shim chunks locally into engine-matched QuickJS bytecode cached
//!   under `<vibex_home>/cache/plugin-bytecode/<engine_tag>/<key>.vbxbc`.
//! - Every cache entry carries a 32-byte HMAC-SHA256 tag computed with a
//!   host-private `0600` key (`.cache-key`) over the canonical header digest
//!   (`BYTECODE_VERSION | profile_tag | shim_version | shims | entry_source`)
//!   and chunk payloads, verified in constant time before any bytecode bytes
//!   are handed to `unsafe { Bundle::bytecode(...) }`.
//! - When Vibex upgrades its embedded `nsh` engine (`BYTECODE_VERSION` changes),
//!   cache lookups miss cleanly, rebuild automatically from `ui/bundle.js`, and
//!   sweep stale sibling engine directories once per process.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};

#[cfg(unix)]
use crate::plugin::unix_o_nofollow_flag;

const CACHE_FILE_MAGIC: &[u8; 8] = b"VBXBC01\0";
const CACHE_KEY_FILENAME: &str = ".cache-key";
const CACHE_KEY_BYTES: usize = 32;
const MAX_BYTECODE_CACHE_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_SINGLE_CHUNK_BYTECODE_BYTES: usize = 4 * 1024 * 1024;
const MAX_CHUNK_ID_BYTES: usize = 256;
const MAX_CHUNKS_PER_ENTRY: usize = 16;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Compiled QuickJS bytecode for a plugin's entry module and injected virtual
/// module shims (`@vibex/api`, `@vibex/ui`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledPluginBytecode {
    pub entry_bytecode: Vec<u8>,
    pub shim_chunks: Vec<(String, Vec<u8>)>,
    pub cache_hit: bool,
}

/// Host-local, engine-versioned, HMAC-authenticated bytecode cache shared by
/// Desktop (`apps/desktop`) and headless Server (`apps/server`).
#[derive(Debug, Clone)]
pub struct PluginBytecodeCache {
    cache_root: PathBuf,
}

impl PluginBytecodeCache {
    /// Opens the cache rooted at `<vibex_home>/cache/plugin-bytecode`.
    pub fn for_home(home_dir: &Path) -> Self {
        Self {
            cache_root: home_dir.join("cache").join("plugin-bytecode"),
        }
    }

    /// Opens the cache at an explicit root directory (primarily for tests).
    pub fn new(cache_root: impl Into<PathBuf>) -> Self {
        Self {
            cache_root: cache_root.into(),
        }
    }

    pub fn cache_root(&self) -> &Path {
        &self.cache_root
    }

    /// Computes the sanitized directory tag for `bytecode_version` (e.g.
    /// `quickjs-ng-0.18.0+d7215b0/bc29/le` → `eng-<16 hex chars>`).
    pub fn engine_dir_tag(bytecode_version: &str) -> String {
        let digest = Sha256::digest(bytecode_version.as_bytes());
        let hex = encode_hex(&digest[..8]);
        format!("eng-{hex}")
    }

    /// Computes the 32-byte domain-separated cache digest binding engine
    /// bytecode version, UI surface profile, virtual shim sources, and plugin
    /// JS entry source.
    pub fn compute_cache_digest(
        bytecode_version: &str,
        profile_tag: &str,
        shim_version: &str,
        shims: &[(&str, &str)],
        entry_source: &str,
    ) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hash_len_prefixed(&mut hasher, b"vibex-plugin-bc-v1");
        hash_len_prefixed(&mut hasher, bytecode_version.as_bytes());
        hash_len_prefixed(&mut hasher, profile_tag.as_bytes());
        hash_len_prefixed(&mut hasher, shim_version.as_bytes());
        hasher.update((shims.len() as u64).to_le_bytes());
        for &(specifier, source) in shims {
            hash_len_prefixed(&mut hasher, specifier.as_bytes());
            hash_len_prefixed(&mut hasher, source.as_bytes());
        }
        hash_len_prefixed(&mut hasher, entry_source.as_bytes());
        let out = hasher.finalize();
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&out);
        bytes
    }

    /// Returns verified cached QuickJS bytecode for this exact
    /// `(bytecode_version, profile_tag, shim_version, shims, entry_source)`
    /// tuple, or invokes `compile` to produce fresh bytecode, stores it
    /// atomically under the host-private HMAC key, and prunes stale engine
    /// directories from older `nsh` versions.
    pub fn get_or_compile<F>(
        &self,
        bytecode_version: &str,
        profile_tag: &str,
        shim_version: &str,
        shims: &[(&str, &str)],
        entry_source: &str,
        compile: F,
    ) -> Result<CompiledPluginBytecode, String>
    where
        F: FnOnce() -> Result<(Vec<u8>, Vec<(String, Vec<u8>)>), String>,
    {
        let engine_tag = Self::engine_dir_tag(bytecode_version);
        let key_digest = Self::compute_cache_digest(
            bytecode_version,
            profile_tag,
            shim_version,
            shims,
            entry_source,
        );
        let expected_shim_ids: Vec<&str> = shims.iter().map(|(id, _)| *id).collect();
        let engine_dir = self.cache_root.join(&engine_tag);
        let entry_path = engine_dir.join(format!("{}.vbxbc", encode_hex(&key_digest[..16])));

        let host_key = self.load_or_create_host_key().ok();
        if let Some(ref secret) = host_key
            && let Some((entry_bytecode, shim_chunks)) =
                read_verified_entry(&entry_path, secret, &key_digest, &expected_shim_ids)
        {
            self.prune_stale_engine_dirs_once(&engine_tag);
            return Ok(CompiledPluginBytecode {
                entry_bytecode,
                shim_chunks,
                cache_hit: true,
            });
        }

        let (entry_bytecode, shim_chunks) = compile()?;
        if entry_bytecode.is_empty() {
            return Err("bytecode compiler returned empty entry module".to_owned());
        }
        if shim_chunks.len() != expected_shim_ids.len() {
            return Err(format!(
                "bytecode compiler returned {} shim chunks, expected {}",
                shim_chunks.len(),
                expected_shim_ids.len()
            ));
        }

        if let Some(ref secret) = host_key {
            if let Ok(encoded) =
                encode_authenticated_entry(secret, &key_digest, &entry_bytecode, &shim_chunks)
                && encoded.len() <= MAX_BYTECODE_CACHE_FILE_BYTES
            {
                let _ = write_file_atomic(&engine_dir, &entry_path, &encoded);
            }
            self.prune_stale_engine_dirs_once(&engine_tag);
        }

        Ok(CompiledPluginBytecode {
            entry_bytecode,
            shim_chunks,
            cache_hit: false,
        })
    }

    /// Removes stale sibling engine bytecode directories produced by older
    /// `nsh` versions (everything in `cache_root` starting with `eng-` except
    /// `current_engine_tag`).
    pub fn prune_stale_engine_dirs(&self, current_engine_tag: &str) -> usize {
        let Ok(entries) = fs::read_dir(&self.cache_root) else {
            return 0;
        };
        let mut removed = 0usize;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.starts_with("eng-")
                && name != current_engine_tag
                && fs::remove_dir_all(&path).is_ok()
            {
                removed += 1;
            }
        }
        removed
    }

    fn prune_stale_engine_dirs_once(&self, current_engine_tag: &str) {
        static PRUNED: OnceLock<Mutex<BTreeSet<(PathBuf, String)>>> = OnceLock::new();
        let cache = PRUNED.get_or_init(|| Mutex::new(BTreeSet::new()));
        let key = (self.cache_root.clone(), current_engine_tag.to_owned());
        {
            let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.insert(key) {
                return;
            }
        }
        let _ = self.prune_stale_engine_dirs(current_engine_tag);
    }

    fn load_or_create_host_key(&self) -> Result<[u8; CACHE_KEY_BYTES], String> {
        fs::create_dir_all(&self.cache_root).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            let _ = fs::set_permissions(&self.cache_root, fs::Permissions::from_mode(0o700));
        }

        let key_path = self.cache_root.join(CACHE_KEY_FILENAME);
        if let Some(existing) = read_regular_file_bounded(&key_path, CACHE_KEY_BYTES + 1)
            && existing.len() == CACHE_KEY_BYTES
        {
            let mut key = [0u8; CACHE_KEY_BYTES];
            key.copy_from_slice(&existing);
            return Ok(key);
        }

        let fresh = generate_host_cache_key(&self.cache_root);
        let _ = write_file_atomic(&self.cache_root, &key_path, &fresh);
        // Re-read in case another process raced to initialize `.cache-key`.
        if let Some(existing) = read_regular_file_bounded(&key_path, CACHE_KEY_BYTES + 1)
            && existing.len() == CACHE_KEY_BYTES
        {
            let mut key = [0u8; CACHE_KEY_BYTES];
            key.copy_from_slice(&existing);
            return Ok(key);
        }
        Ok(fresh)
    }
}

fn hash_len_prefixed(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn generate_host_cache_key(cache_root: &Path) -> [u8; CACHE_KEY_BYTES] {
    #[cfg(unix)]
    {
        if let Ok(mut f) = fs::File::open("/dev/urandom") {
            let mut buf = [0u8; CACHE_KEY_BYTES];
            if f.read_exact(&mut buf).is_ok() {
                return buf;
            }
        }
    }
    let mut hasher = Sha256::new();
    let now_nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.update(now_nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher.update(TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed).to_le_bytes());
    hasher.update(cache_root.to_string_lossy().as_bytes());
    let stack_addr = (&now_nanos as *const u128) as usize;
    hasher.update(stack_addr.to_le_bytes());
    let digest = hasher.finalize();
    let mut key = [0u8; CACHE_KEY_BYTES];
    key.copy_from_slice(&digest);
    key
}

/// RFC 2104 HMAC-SHA256 over `data` with 32-byte `key`.
fn hmac_sha256(key: &[u8; CACHE_KEY_BYTES], data: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..CACHE_KEY_BYTES {
        ipad[i] ^= key[i];
        opad[i] ^= key[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_digest);
    let outer_digest = outer.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer_digest);
    out
}

fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn encode_authenticated_entry(
    secret: &[u8; CACHE_KEY_BYTES],
    key_digest: &[u8; 32],
    entry_bytecode: &[u8],
    shim_chunks: &[(String, Vec<u8>)],
) -> Result<Vec<u8>, String> {
    let total_chunks = 1usize
        .checked_add(shim_chunks.len())
        .ok_or_else(|| "chunk count overflow".to_owned())?;
    if total_chunks > MAX_CHUNKS_PER_ENTRY {
        return Err("too many bytecode chunks for cache envelope".to_owned());
    }
    if entry_bytecode.is_empty() || entry_bytecode.len() > MAX_SINGLE_CHUNK_BYTECODE_BYTES {
        return Err("entry bytecode exceeds cache bounds".to_owned());
    }

    let mut payload = Vec::with_capacity(64 + entry_bytecode.len());
    payload.extend_from_slice(key_digest);
    payload.extend_from_slice(&(total_chunks as u32).to_le_bytes());

    // Chunk 0 is always the entry bundle (`bundle.js`).
    write_chunk_record(&mut payload, "bundle.js", entry_bytecode)?;
    for (id, bytes) in shim_chunks {
        write_chunk_record(&mut payload, id, bytes)?;
    }

    let mac = hmac_sha256(secret, &payload);
    let mut out = Vec::with_capacity(CACHE_FILE_MAGIC.len() + mac.len() + payload.len());
    out.extend_from_slice(CACHE_FILE_MAGIC);
    out.extend_from_slice(&mac);
    out.extend_from_slice(&payload);
    Ok(out)
}

fn write_chunk_record(out: &mut Vec<u8>, id: &str, bytes: &[u8]) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_CHUNK_ID_BYTES {
        return Err(format!("invalid bytecode chunk id `{id}`"));
    }
    if bytes.is_empty() || bytes.len() > MAX_SINGLE_CHUNK_BYTECODE_BYTES {
        return Err(format!("bytecode chunk `{id}` exceeds cache bounds"));
    }
    out.extend_from_slice(&(id.len() as u32).to_le_bytes());
    out.extend_from_slice(id.as_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    Ok(())
}

type VerifiedCachedChunks = (Vec<u8>, Vec<(String, Vec<u8>)>);

fn read_verified_entry(
    path: &Path,
    secret: &[u8; CACHE_KEY_BYTES],
    expected_key_digest: &[u8; 32],
    expected_shim_ids: &[&str],
) -> Option<VerifiedCachedChunks> {
    let raw = read_regular_file_bounded(path, MAX_BYTECODE_CACHE_FILE_BYTES)?;
    let header_len = CACHE_FILE_MAGIC.len() + 32;
    if raw.len() < header_len + 36 {
        return None;
    }
    if &raw[..CACHE_FILE_MAGIC.len()] != CACHE_FILE_MAGIC {
        return None;
    }
    let mut stored_mac = [0u8; 32];
    stored_mac.copy_from_slice(&raw[CACHE_FILE_MAGIC.len()..header_len]);
    let payload = &raw[header_len..];
    let computed_mac = hmac_sha256(secret, payload);
    if !constant_time_eq_32(&stored_mac, &computed_mac) {
        return None;
    }

    let mut stored_digest = [0u8; 32];
    stored_digest.copy_from_slice(&payload[..32]);
    if !constant_time_eq_32(&stored_digest, expected_key_digest) {
        return None;
    }

    let mut pos = 32usize;
    let chunk_count = read_u32_le(payload, &mut pos)? as usize;
    if chunk_count == 0
        || chunk_count > MAX_CHUNKS_PER_ENTRY
        || chunk_count != expected_shim_ids.len() + 1
    {
        return None;
    }

    let (entry_id, entry_bytes) = read_chunk_record(payload, &mut pos)?;
    if entry_id != "bundle.js" {
        return None;
    }
    let mut shims = Vec::with_capacity(expected_shim_ids.len());
    for &expected_id in expected_shim_ids {
        let (id, bytes) = read_chunk_record(payload, &mut pos)?;
        if id != expected_id {
            return None;
        }
        shims.push((id, bytes));
    }
    if pos != payload.len() {
        return None;
    }
    Some((entry_bytes, shims))
}

fn read_u32_le(buf: &[u8], pos: &mut usize) -> Option<u32> {
    let end = pos.checked_add(4)?;
    if end > buf.len() {
        return None;
    }
    let arr: [u8; 4] = buf[*pos..end].try_into().ok()?;
    *pos = end;
    Some(u32::from_le_bytes(arr))
}

fn read_chunk_record(buf: &[u8], pos: &mut usize) -> Option<(String, Vec<u8>)> {
    let id_len = read_u32_le(buf, pos)? as usize;
    if id_len == 0 || id_len > MAX_CHUNK_ID_BYTES {
        return None;
    }
    let id_end = pos.checked_add(id_len)?;
    if id_end > buf.len() {
        return None;
    }
    let id = std::str::from_utf8(&buf[*pos..id_end]).ok()?.to_owned();
    *pos = id_end;

    let bytes_len = read_u32_le(buf, pos)? as usize;
    if bytes_len == 0 || bytes_len > MAX_SINGLE_CHUNK_BYTECODE_BYTES {
        return None;
    }
    let bytes_end = pos.checked_add(bytes_len)?;
    if bytes_end > buf.len() {
        return None;
    }
    let bytes = buf[*pos..bytes_end].to_vec();
    *pos = bytes_end;
    Some((id, bytes))
}

fn read_regular_file_bounded(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return None;
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        opts.custom_flags(unix_o_nofollow_flag());
    }
    let file = opts.open(path).ok()?;
    let fmeta = file.metadata().ok()?;
    if !fmeta.is_file() || fmeta.len() > max_bytes as u64 {
        return None;
    }
    let mut out = Vec::with_capacity(fmeta.len().min(64 * 1024) as usize);
    file.take(max_bytes as u64 + 1).read_to_end(&mut out).ok()?;
    if out.len() > max_bytes {
        return None;
    }
    Some(out)
}

fn write_file_atomic(dir: &Path, final_path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = dir.join(format!(".tmp.{}.{seq}", std::process::id()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        opts.mode(0o600);
    }
    let mut file = opts.open(&tmp_path).map_err(|e| e.to_string())?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&tmp_path);
        return Err(err.to_string());
    }
    drop(file);
    if let Err(err) = fs::rename(&tmp_path, final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[test]
    fn bytecode_cache_hits_on_repeat_rebuilds_on_engine_bump_and_prunes_stale_dirs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = PluginBytecodeCache::for_home(dir.path());
        let shims = &[
            ("@vibex/api", "export const v = 1;"),
            ("@vibex/ui", "export const View = () => null;"),
        ];
        let entry = "import { v } from '@vibex/api'; export default v;";
        let compiles = AtomicUsize::new(0);

        let first = cache
            .get_or_compile("qjs-0.18/bc29/le", "desktop", "1", shims, entry, || {
                compiles.fetch_add(1, Ordering::SeqCst);
                Ok((
                    vec![1, 2, 3, 4],
                    vec![
                        ("@vibex/api".to_owned(), vec![10, 11]),
                        ("@vibex/ui".to_owned(), vec![20, 21]),
                    ],
                ))
            })
            .expect("first compile");
        assert!(!first.cache_hit);
        assert_eq!(compiles.load(Ordering::SeqCst), 1);

        let second = cache
            .get_or_compile("qjs-0.18/bc29/le", "desktop", "1", shims, entry, || {
                compiles.fetch_add(1, Ordering::SeqCst);
                panic!("must serve from verified disk cache");
            })
            .expect("second hit");
        assert!(second.cache_hit);
        assert_eq!(second.entry_bytecode, first.entry_bytecode);
        assert_eq!(second.shim_chunks, first.shim_chunks);
        assert_eq!(compiles.load(Ordering::SeqCst), 1);

        let old_dir = cache
            .cache_root()
            .join(PluginBytecodeCache::engine_dir_tag("qjs-0.18/bc29/le"));
        assert!(old_dir.is_dir());

        // Upgrading nsh (`BYTECODE_VERSION` changes) misses cleanly, recompiles
        // from the same JS source, and sweeps the old engine cache directory.
        let upgraded = cache
            .get_or_compile("qjs-0.19/bc30/le", "desktop", "1", shims, entry, || {
                compiles.fetch_add(1, Ordering::SeqCst);
                Ok((
                    vec![9, 8, 7, 6],
                    vec![
                        ("@vibex/api".to_owned(), vec![30, 31]),
                        ("@vibex/ui".to_owned(), vec![40, 41]),
                    ],
                ))
            })
            .expect("upgrade recompile");
        assert!(!upgraded.cache_hit);
        assert_eq!(compiles.load(Ordering::SeqCst), 2);
        assert_eq!(upgraded.entry_bytecode, vec![9, 8, 7, 6]);
        assert!(
            !old_dir.exists(),
            "stale engine bytecode directory should be pruned automatically"
        );
    }

    #[test]
    fn bytecode_cache_rejects_tampered_file_and_recompiles() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cache = PluginBytecodeCache::new(dir.path().join("bc-cache"));
        let shims = &[("@vibex/api", "export const a = 1;")];
        let entry = "export default 42;";

        let first = cache
            .get_or_compile("qjs-0.18/bc29/le", "headless", "1", shims, entry, || {
                Ok((
                    vec![0xaa, 0xbb, 0xcc],
                    vec![("@vibex/api".to_owned(), vec![0xdd, 0xee])],
                ))
            })
            .expect("seed cache");
        assert!(!first.cache_hit);

        let engine_dir = cache
            .cache_root()
            .join(PluginBytecodeCache::engine_dir_tag("qjs-0.18/bc29/le"));
        let digest = PluginBytecodeCache::compute_cache_digest(
            "qjs-0.18/bc29/le",
            "headless",
            "1",
            shims,
            entry,
        );
        let file_path = engine_dir.join(format!("{}.vbxbc", encode_hex(&digest[..16])));
        let mut tampered = fs::read(&file_path).expect("read cached entry");
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        fs::write(&file_path, tampered).expect("write tampered entry");

        // Tampered file fails HMAC check and forces clean recompile.
        let rebuilt = cache
            .get_or_compile("qjs-0.18/bc29/le", "headless", "1", shims, entry, || {
                Ok((
                    vec![0x11, 0x22, 0x33],
                    vec![("@vibex/api".to_owned(), vec![0x44, 0x55])],
                ))
            })
            .expect("rebuild after tamper");
        assert!(!rebuilt.cache_hit);
        assert_eq!(rebuilt.entry_bytecode, vec![0x11, 0x22, 0x33]);
    }
}
