use std::fmt;
use std::io::{Read, Write};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
#[cfg(not(target_family = "wasm"))]
use rand_core::{OsRng, RngCore};
use serde::Serialize;
use serde_json::Value as JsonValue;
use sha2::Sha256;
use vibex_core::{
    CorrelationId, ErrorCategory, RelayEncryptedFrame, RelayErrorCode, RelayFrameId,
    RelayFrameKind, RelayPeerId, RelayPlaintextEnvelope, RelayProtocolVersion, RelayRoomId,
    RelaySessionId, VibexError, VibexResult, unix_timestamp_ms,
};
use x25519_dalek::{PublicKey, StaticSecret};

const KEY_SIZE: usize = 32;
const NONCE_SIZE: usize = 24;

pub const RELAY_CRYPTO_SUITE_V1: &str = "x25519-hkdf-sha256-xchacha20poly1305-v1";
pub const RELAY_CRYPTO_SUITE_V2: &str = "x25519-hkdf-sha256-xchacha20poly1305-v2";
/// Handshake capability advertised by peers whose [`RelaySession::open_json`]
/// can inflate raw-deflate compressed plaintext envelopes prefixed with
/// [`PLAINTEXT_DEFLATE_MAGIC`].
pub const RELAY_CAPABILITY_PLAINTEXT_DEFLATE_V1: &str = "plaintext_deflate_v1";

/// Handshake capability advertised by peers whose [`RelaySession::open_frame`]
/// accepts binary plaintexts ([`RelaySession::seal_binary`]): raw bytes after
/// the envelope instead of base64url inside it. Sealing one for a peer that
/// did not advertise it ends that peer's session, so callers enable
/// [`RelaySession::set_binary_outbound`] only after seeing it.
pub const RELAY_CAPABILITY_BINARY_V1: &str = "relay_binary_v1";

/// Leading marker byte of a deflate frame: raw deflate follows. A JSON
/// object always starts with `{` and a Remote v2 binary frame with `VBX2`, so
/// neither can be mistaken for one.
pub const DEFLATE_FRAME_MAGIC: u8 = 0x01;
/// Leading marker byte of a binary plaintext: a 4-byte big-endian envelope
/// length, the envelope JSON, then the raw payload bytes.
const PLAINTEXT_BINARY_MAGIC: u8 = 0x02;
/// Skip compression on small control/heartbeat/auth frames where deflate adds
/// overhead without meaningful wire savings.
const PLAINTEXT_DEFLATE_MIN_BYTES: usize = 512;
/// Hard ceiling on decompressed plaintext size to reject zip-bomb frames.
const MAX_DECOMPRESSED_PLAINTEXT_BYTES: usize = 16 * 1024 * 1024;
/// What `business_payload_json` holds in the envelope of a binary plaintext
/// (`{"encoding": "remote_binary_raw"}`).
pub const RELAY_BINARY_PLAINTEXT_ENCODING: &str = "remote_binary_raw";

/// Why a deflate frame could not be inflated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeflateFrameError {
    /// Not a deflate frame, or the deflate stream is corrupt.
    Invalid,
    /// It inflates past the caller's limit (a decompression bomb).
    TooLarge,
}

/// Compresses `bytes` into a deflate frame ([`DEFLATE_FRAME_MAGIC`] followed
/// by raw deflate), or `None` when `bytes` is shorter than `min_bytes` or the
/// frame would not be smaller. Each call is independent: nothing is shared
/// between frames, so one frame's contents never affect another's size.
///
/// The one codec for Remote traffic: the Relay's `plaintext_deflate_v1`
/// plaintexts and the Direct `frame_deflate_v1` WebSocket frames.
pub fn deflate_frame(bytes: &[u8], min_bytes: usize) -> Option<Vec<u8>> {
    if bytes.len() < min_bytes {
        return None;
    }
    let mut encoder = DeflateEncoder::new(vec![DEFLATE_FRAME_MAGIC], Compression::fast());
    encoder.write_all(bytes).ok()?;
    encoder
        .finish()
        .ok()
        .filter(|compressed| compressed.len() < bytes.len())
}

/// Whether `bytes` is a deflate frame.
pub fn is_deflate_frame(bytes: &[u8]) -> bool {
    bytes.first() == Some(&DEFLATE_FRAME_MAGIC)
}

/// Inflates a deflate frame, refusing to produce more than `max_bytes`.
pub fn inflate_frame(bytes: &[u8], max_bytes: usize) -> Result<Vec<u8>, DeflateFrameError> {
    if !is_deflate_frame(bytes) {
        return Err(DeflateFrameError::Invalid);
    }
    let decoder = DeflateDecoder::new(&bytes[1..]);
    let mut limited = decoder.take((max_bytes as u64).saturating_add(1));
    let mut inflated = Vec::new();
    limited
        .read_to_end(&mut inflated)
        .map_err(|_| DeflateFrameError::Invalid)?;
    if inflated.len() > max_bytes {
        return Err(DeflateFrameError::TooLarge);
    }
    Ok(inflated)
}

/// An opened Relay frame: its envelope and, for a binary plaintext
/// ([`RelaySession::seal_binary`]), the raw payload.
#[derive(Clone, PartialEq)]
pub struct RelayOpenedFrame {
    pub envelope: RelayPlaintextEnvelope,
    pub binary: Option<Vec<u8>>,
}

impl fmt::Debug for RelayOpenedFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayOpenedFrame")
            .field("envelope", &self.envelope)
            .field("binary_len", &self.binary.as_ref().map(Vec::len))
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayCryptoSuite {
    LegacyV1,
    DirectionalV2,
}

impl RelayCryptoSuite {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LegacyV1 => RELAY_CRYPTO_SUITE_V1,
            Self::DirectionalV2 => RELAY_CRYPTO_SUITE_V2,
        }
    }

    pub fn negotiate(value: Option<&str>) -> VibexResult<Self> {
        match value {
            None | Some(RELAY_CRYPTO_SUITE_V1) => Ok(Self::LegacyV1),
            Some(RELAY_CRYPTO_SUITE_V2) => Ok(Self::DirectionalV2),
            Some(_) => Err(relay_error(
                RelayErrorCode::UnsupportedProtocol,
                "relay crypto suite is not supported",
            )),
        }
    }
}

pub struct RelayKeypair {
    secret: StaticSecret,
    public_key: PublicKey,
}

impl RelayKeypair {
    pub fn generate() -> Self {
        #[cfg(not(target_family = "wasm"))]
        {
            let secret = StaticSecret::random_from_rng(OsRng);
            let public_key = PublicKey::from(&secret);
            Self { secret, public_key }
        }
        #[cfg(target_family = "wasm")]
        {
            let mut bytes = [0_u8; KEY_SIZE];
            let crypto = web_sys::window()
                .and_then(|window| window.crypto().ok())
                .expect("browser crypto is required for Relay session keys");
            crypto
                .get_random_values_with_u8_array(&mut bytes)
                .expect("browser crypto failed to generate Relay session keys");
            Self::from_private_key_bytes(bytes)
        }
    }

    pub fn from_private_key_bytes(bytes: [u8; KEY_SIZE]) -> Self {
        let secret = StaticSecret::from(bytes);
        let public_key = PublicKey::from(&secret);
        Self { secret, public_key }
    }

    pub fn from_private_key_base64url(value: &str) -> VibexResult<Self> {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let bytes = URL_SAFE_NO_PAD.decode(value).map_err(|_| {
            relay_error(
                RelayErrorCode::CryptoSetupFailed,
                "relay private key was not valid base64url",
            )
        })?;
        let bytes: [u8; KEY_SIZE] = bytes.try_into().map_err(|_| {
            relay_error(
                RelayErrorCode::CryptoSetupFailed,
                "relay private key had an invalid length",
            )
        })?;
        Ok(Self::from_private_key_bytes(bytes))
    }

    pub fn public_key_base64(&self) -> String {
        BASE64.encode(self.public_key.as_bytes())
    }

    pub fn public_key_bytes(&self) -> [u8; KEY_SIZE] {
        self.public_key.to_bytes()
    }

    pub fn private_key_bytes(&self) -> [u8; KEY_SIZE] {
        self.secret.to_bytes()
    }
}

impl fmt::Debug for RelayKeypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayKeypair")
            .field("public_key", &self.public_key_base64())
            .field("secret", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelaySessionConfig {
    pub room_id: RelayRoomId,
    pub session_id: RelaySessionId,
    pub local_peer_id: RelayPeerId,
    pub remote_peer_id: RelayPeerId,
}

pub struct RelaySession {
    config: RelaySessionConfig,
    suite: RelayCryptoSuite,
    send_cipher: XChaCha20Poly1305,
    receive_cipher: XChaCha20Poly1305,
    send_key: [u8; KEY_SIZE],
    receive_key: [u8; KEY_SIZE],
    next_send_counter: u64,
    next_receive_counter: u64,
    compress_outbound: bool,
    binary_outbound: bool,
}

impl RelaySession {
    pub fn session_id(&self) -> &RelaySessionId {
        &self.config.session_id
    }

    pub fn remote_peer_id(&self) -> &RelayPeerId {
        &self.config.remote_peer_id
    }

    /// Enables or disables raw-deflate compression for outbound E2EE
    /// plaintexts. Callers should enable this only after confirming the peer
    /// advertised [`RELAY_CAPABILITY_PLAINTEXT_DEFLATE_V1`].
    pub fn set_compress_outbound(&mut self, enabled: bool) {
        self.compress_outbound = enabled;
    }

    pub fn compress_outbound(&self) -> bool {
        self.compress_outbound
    }

    /// Lets [`Self::seal_binary`] send raw bytes. Callers enable this only
    /// after the peer advertised [`RELAY_CAPABILITY_BINARY_V1`]; until then
    /// `seal_binary` keeps the base64url envelope every peer understands.
    pub fn set_binary_outbound(&mut self, enabled: bool) {
        self.binary_outbound = enabled;
    }

    pub fn binary_outbound(&self) -> bool {
        self.binary_outbound
    }

    pub fn establish(
        local_keypair: &RelayKeypair,
        remote_public_key_base64: &str,
        config: RelaySessionConfig,
    ) -> VibexResult<Self> {
        Self::establish_with_suite(
            local_keypair,
            remote_public_key_base64,
            config,
            RelayCryptoSuite::LegacyV1,
            None,
        )
    }

    /// Establish a fresh session with endpoint-bound, direction-specific keys.
    /// The endpoint is part of the transcript context and must be the same
    /// canonical URL on both peers; reconnects should always use a new session.
    pub fn establish_with_endpoint(
        local_keypair: &RelayKeypair,
        remote_public_key_base64: &str,
        config: RelaySessionConfig,
        endpoint: Option<&str>,
    ) -> VibexResult<Self> {
        Self::establish_with_suite(
            local_keypair,
            remote_public_key_base64,
            config,
            RelayCryptoSuite::DirectionalV2,
            endpoint,
        )
    }

    pub fn establish_with_suite(
        local_keypair: &RelayKeypair,
        remote_public_key_base64: &str,
        config: RelaySessionConfig,
        suite: RelayCryptoSuite,
        endpoint: Option<&str>,
    ) -> VibexResult<Self> {
        let remote_public_key = decode_public_key(remote_public_key_base64)?;
        let shared_secret = local_keypair.secret.diffie_hellman(&remote_public_key);
        if !shared_secret.was_contributory() {
            return Err(relay_error(
                RelayErrorCode::CryptoSetupFailed,
                "relay key agreement did not produce a contributory secret",
            ));
        }
        let (send_key, receive_key) = match suite {
            RelayCryptoSuite::LegacyV1 => {
                let key = derive_legacy_session_key(
                    shared_secret.as_bytes(),
                    &config,
                    local_keypair.public_key_base64(),
                    remote_public_key_base64,
                )?;
                (key, key)
            }
            RelayCryptoSuite::DirectionalV2 => (
                derive_direction_key(
                    shared_secret.as_bytes(),
                    &config,
                    local_keypair.public_key_base64(),
                    remote_public_key_base64,
                    &config.local_peer_id,
                    endpoint,
                )?,
                derive_direction_key(
                    shared_secret.as_bytes(),
                    &config,
                    local_keypair.public_key_base64(),
                    remote_public_key_base64,
                    &config.remote_peer_id,
                    endpoint,
                )?,
            ),
        };

        Ok(Self {
            config,
            suite,
            send_cipher: XChaCha20Poly1305::new((&send_key).into()),
            receive_cipher: XChaCha20Poly1305::new((&receive_key).into()),
            send_key,
            receive_key,
            next_send_counter: 1,
            next_receive_counter: 1,
            compress_outbound: false,
            binary_outbound: false,
        })
    }

    /// Establish a v2 session from fresh ephemeral X25519 keys.  The static
    /// public keys are included in the KDF context so an ephemeral key cannot
    /// be transplanted to another paired identity, while the actual key
    /// agreement includes only the per-connection ephemeral secret.  Static
    /// identity possession is authenticated by the handshake proof helpers
    /// below before this method is called.
    pub fn establish_with_ephemeral(
        local_ephemeral: &RelayKeypair,
        remote_ephemeral_public_key_base64: &str,
        config: RelaySessionConfig,
        endpoint: Option<&str>,
        local_static_public_key: &str,
        remote_static_public_key: &str,
    ) -> VibexResult<Self> {
        let remote_ephemeral = decode_public_key(remote_ephemeral_public_key_base64)?;
        let shared_secret = local_ephemeral.secret.diffie_hellman(&remote_ephemeral);
        if !shared_secret.was_contributory() {
            return Err(relay_error(
                RelayErrorCode::CryptoSetupFailed,
                "relay ephemeral key agreement did not produce a contributory secret",
            ));
        }
        let (send_key, receive_key) = (
            derive_ephemeral_direction_key(
                shared_secret.as_bytes(),
                &config,
                local_static_public_key,
                remote_static_public_key,
                &local_ephemeral.public_key_base64(),
                remote_ephemeral_public_key_base64,
                &config.local_peer_id,
                endpoint,
            )?,
            derive_ephemeral_direction_key(
                shared_secret.as_bytes(),
                &config,
                local_static_public_key,
                remote_static_public_key,
                &local_ephemeral.public_key_base64(),
                remote_ephemeral_public_key_base64,
                &config.remote_peer_id,
                endpoint,
            )?,
        );
        Ok(Self {
            config,
            suite: RelayCryptoSuite::DirectionalV2,
            send_cipher: XChaCha20Poly1305::new((&send_key).into()),
            receive_cipher: XChaCha20Poly1305::new((&receive_key).into()),
            send_key,
            receive_key,
            next_send_counter: 1,
            next_receive_counter: 1,
            compress_outbound: false,
            binary_outbound: false,
        })
    }

    pub fn seal_json(
        &mut self,
        kind: RelayFrameKind,
        correlation_id: Option<CorrelationId>,
        business_payload_json: JsonValue,
    ) -> VibexResult<RelayEncryptedFrame> {
        self.seal_plaintext(kind, correlation_id, business_payload_json, None, true)
    }

    /// [`Self::seal_json`] for a frame whose caller knows whether it may be
    /// compressed. `compressible: false` (a frame that carries a credential
    /// or a secret) seals it uncompressed even when
    /// [`Self::set_compress_outbound`] is on, so its size never depends on
    /// how well the secret compresses together with the rest of the frame.
    pub fn seal_json_with(
        &mut self,
        kind: RelayFrameKind,
        correlation_id: Option<CorrelationId>,
        business_payload_json: JsonValue,
        compressible: bool,
    ) -> VibexResult<RelayEncryptedFrame> {
        self.seal_plaintext(
            kind,
            correlation_id,
            business_payload_json,
            None,
            compressible,
        )
    }

    /// Seals raw bytes (a Remote v2 binary frame). With
    /// [`Self::set_binary_outbound`] the bytes follow the envelope as they
    /// are; otherwise they travel base64url-encoded in the envelope's
    /// `business_payload_json` (`remote_binary_base64url`), which every peer
    /// understands.
    pub fn seal_binary(
        &mut self,
        kind: RelayFrameKind,
        correlation_id: Option<CorrelationId>,
        bytes: &[u8],
    ) -> VibexResult<RelayEncryptedFrame> {
        if !self.binary_outbound {
            let payload = serde_json::json!({
                "encoding": "remote_binary_base64url",
                "bytes": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes),
            });
            return self.seal_plaintext(kind, correlation_id, payload, None, true);
        }
        self.seal_plaintext(
            kind,
            correlation_id,
            serde_json::json!({ "encoding": RELAY_BINARY_PLAINTEXT_ENCODING }),
            Some(bytes),
            true,
        )
    }

    fn seal_plaintext(
        &mut self,
        kind: RelayFrameKind,
        correlation_id: Option<CorrelationId>,
        business_payload_json: JsonValue,
        binary: Option<&[u8]>,
        compressible: bool,
    ) -> VibexResult<RelayEncryptedFrame> {
        let counter = self.next_send_counter;
        self.next_send_counter = self.next_send_counter.checked_add(1).ok_or_else(|| {
            relay_error(RelayErrorCode::FrameOutOfOrder, "relay counter overflow")
        })?;

        let plaintext = RelayPlaintextEnvelope {
            room_id: self.config.room_id.clone(),
            session_id: self.config.session_id.clone(),
            sender_peer_id: self.config.local_peer_id.clone(),
            recipient_peer_id: self.config.remote_peer_id.clone(),
            correlation_id: correlation_id.clone(),
            kind,
            counter,
            issued_at_ms: unix_timestamp_ms(),
            business_payload_json,
        };
        let envelope_bytes = serde_json::to_vec(&plaintext).map_err(|_| {
            relay_error(
                RelayErrorCode::InvalidFrame,
                "failed to serialize relay plaintext envelope",
            )
        })?;
        let plaintext_bytes = match binary {
            Some(bytes) => encode_binary_plaintext(&envelope_bytes, bytes)?,
            None => envelope_bytes,
        };
        let plaintext_bytes =
            encode_plaintext_bytes(plaintext_bytes, self.compress_outbound && compressible);

        let nonce_bytes = match self.suite {
            RelayCryptoSuite::LegacyV1 => random_nonce()?,
            RelayCryptoSuite::DirectionalV2 => derive_nonce(&self.send_key, counter)?,
        };
        let nonce = XNonce::from_slice(&nonce_bytes);

        let visible = RelayVisibleFrameMetadata {
            protocol_version: RelayProtocolVersion::foundation(),
            room_id: self.config.room_id.clone(),
            session_id: self.config.session_id.clone(),
            sender_peer_id: self.config.local_peer_id.clone(),
            recipient_peer_id: self.config.remote_peer_id.clone(),
            correlation_id: correlation_id.clone(),
            kind,
            counter,
        };
        let aad = associated_data(&visible)?;
        let ciphertext = self
            .send_cipher
            .encrypt(
                nonce,
                Payload {
                    msg: &plaintext_bytes,
                    aad: &aad,
                },
            )
            .map_err(|_| {
                relay_error(RelayErrorCode::CryptoSetupFailed, "relay encryption failed")
            })?;

        Ok(RelayEncryptedFrame {
            protocol_version: RelayProtocolVersion::foundation(),
            room_id: self.config.room_id.clone(),
            session_id: self.config.session_id.clone(),
            frame_id: RelayFrameId::new(),
            sender_peer_id: self.config.local_peer_id.clone(),
            recipient_peer_id: self.config.remote_peer_id.clone(),
            correlation_id,
            kind,
            nonce: BASE64.encode(nonce_bytes),
            ciphertext: BASE64.encode(ciphertext),
            counter,
            created_at_ms: unix_timestamp_ms(),
        })
    }

    /// Opens a frame that carries JSON. A binary plaintext
    /// ([`Self::seal_binary`]) is refused; use [`Self::open_frame`] where
    /// one may arrive.
    pub fn open_json(
        &mut self,
        frame: &RelayEncryptedFrame,
    ) -> VibexResult<RelayPlaintextEnvelope> {
        let opened = self.open_frame(frame)?;
        if opened.binary.is_some() {
            return Err(relay_error(
                RelayErrorCode::InvalidFrame,
                "relay frame carried binary data where JSON was expected",
            ));
        }
        Ok(opened.envelope)
    }

    /// Opens a frame that carries JSON or a binary plaintext.
    pub fn open_frame(&mut self, frame: &RelayEncryptedFrame) -> VibexResult<RelayOpenedFrame> {
        self.validate_visible_frame(frame)?;

        let expected = self.next_receive_counter;
        if frame.counter < expected {
            return Err(relay_error(
                RelayErrorCode::ReplayDetected,
                "relay frame counter was already accepted",
            ));
        }
        if frame.counter > expected {
            return Err(relay_error(
                RelayErrorCode::FrameOutOfOrder,
                "relay frame counter arrived out of order",
            ));
        }

        let nonce = decode_nonce(&frame.nonce)?;
        let ciphertext = decode_ciphertext(&frame.ciphertext)?;
        let visible = RelayVisibleFrameMetadata {
            protocol_version: frame.protocol_version,
            room_id: frame.room_id.clone(),
            session_id: frame.session_id.clone(),
            sender_peer_id: frame.sender_peer_id.clone(),
            recipient_peer_id: frame.recipient_peer_id.clone(),
            correlation_id: frame.correlation_id.clone(),
            kind: frame.kind,
            counter: frame.counter,
        };
        let aad = associated_data(&visible)?;
        let plaintext_bytes = self
            .receive_cipher
            .decrypt(
                XNonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| {
                relay_error(
                    RelayErrorCode::DecryptFailed,
                    "relay frame failed authenticated decryption",
                )
            })?;
        if self.suite == RelayCryptoSuite::DirectionalV2 {
            let expected_nonce = derive_nonce(&self.receive_key, frame.counter)?;
            if nonce != expected_nonce {
                return Err(relay_error(
                    RelayErrorCode::InvalidFrame,
                    "relay frame nonce does not match its direction and counter",
                ));
            }
        }
        let plaintext_bytes = decode_plaintext_bytes(&plaintext_bytes)?;
        let (envelope_json, binary) = split_binary_plaintext(plaintext_bytes)?;
        let plaintext: RelayPlaintextEnvelope =
            serde_json::from_slice(&envelope_json).map_err(|_| {
                relay_error(
                    RelayErrorCode::InvalidFrame,
                    "relay plaintext envelope was not valid JSON",
                )
            })?;

        self.validate_plaintext_matches_frame(frame, &plaintext)?;
        self.next_receive_counter = self.next_receive_counter.checked_add(1).ok_or_else(|| {
            relay_error(
                RelayErrorCode::FrameOutOfOrder,
                "relay receive counter overflow",
            )
        })?;

        Ok(RelayOpenedFrame {
            envelope: plaintext,
            binary,
        })
    }

    fn validate_visible_frame(&self, frame: &RelayEncryptedFrame) -> VibexResult<()> {
        if frame.protocol_version != RelayProtocolVersion::foundation() {
            return Err(relay_error(
                RelayErrorCode::UnsupportedProtocol,
                "unsupported relay protocol version",
            ));
        }
        if frame.room_id != self.config.room_id || frame.session_id != self.config.session_id {
            return Err(relay_error(
                RelayErrorCode::InvalidRoom,
                "relay frame does not belong to this room or session",
            ));
        }
        if frame.sender_peer_id != self.config.remote_peer_id {
            return Err(relay_error(
                RelayErrorCode::InvalidFrame,
                "relay frame sender does not match the remote peer",
            ));
        }
        if frame.recipient_peer_id != self.config.local_peer_id {
            return Err(relay_error(
                RelayErrorCode::InvalidFrame,
                "relay frame recipient does not match the local peer",
            ));
        }
        Ok(())
    }

    fn validate_plaintext_matches_frame(
        &self,
        frame: &RelayEncryptedFrame,
        plaintext: &RelayPlaintextEnvelope,
    ) -> VibexResult<()> {
        if plaintext.room_id != frame.room_id
            || plaintext.session_id != frame.session_id
            || plaintext.sender_peer_id != frame.sender_peer_id
            || plaintext.recipient_peer_id != frame.recipient_peer_id
            || plaintext.correlation_id != frame.correlation_id
            || plaintext.kind != frame.kind
            || plaintext.counter != frame.counter
        {
            return Err(relay_error(
                RelayErrorCode::InvalidFrame,
                "relay plaintext metadata does not match the encrypted frame",
            ));
        }
        Ok(())
    }
}

#[cfg(not(target_family = "wasm"))]
fn random_nonce() -> VibexResult<[u8; NONCE_SIZE]> {
    let mut nonce = [0_u8; NONCE_SIZE];
    OsRng.fill_bytes(&mut nonce);
    Ok(nonce)
}

#[cfg(target_family = "wasm")]
fn random_nonce() -> VibexResult<[u8; NONCE_SIZE]> {
    let mut nonce = [0_u8; NONCE_SIZE];
    let crypto = web_sys::window()
        .and_then(|window| window.crypto().ok())
        .ok_or_else(|| {
            relay_error(
                RelayErrorCode::CryptoSetupFailed,
                "browser crypto is unavailable for legacy Relay nonce generation",
            )
        })?;
    crypto
        .get_random_values_with_u8_array(&mut nonce)
        .map_err(|_| {
            relay_error(
                RelayErrorCode::CryptoSetupFailed,
                "browser crypto failed to generate a legacy Relay nonce",
            )
        })?;
    Ok(nonce)
}

#[allow(clippy::too_many_arguments)]
pub fn relay_transcript_hash(
    protocol_version: RelayProtocolVersion,
    endpoint: &str,
    room_id: &RelayRoomId,
    session_id: &RelaySessionId,
    first_peer_id: &RelayPeerId,
    first_public_key: &str,
    second_peer_id: &RelayPeerId,
    second_public_key: &str,
    permission_context: Option<&str>,
    crypto_suite: RelayCryptoSuite,
) -> VibexResult<String> {
    relay_transcript_hash_with_ephemeral(
        protocol_version,
        endpoint,
        room_id,
        session_id,
        first_peer_id,
        first_public_key,
        "",
        second_peer_id,
        second_public_key,
        "",
        permission_context,
        crypto_suite,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn relay_transcript_hash_with_ephemeral(
    protocol_version: RelayProtocolVersion,
    endpoint: &str,
    room_id: &RelayRoomId,
    session_id: &RelaySessionId,
    first_peer_id: &RelayPeerId,
    first_public_key: &str,
    first_ephemeral_public_key: &str,
    second_peer_id: &RelayPeerId,
    second_public_key: &str,
    second_ephemeral_public_key: &str,
    permission_context: Option<&str>,
    crypto_suite: RelayCryptoSuite,
) -> VibexResult<String> {
    use sha2::Digest as _;
    let transcript = relay_handshake_transcript(
        protocol_version,
        endpoint,
        room_id,
        Some(session_id),
        first_peer_id,
        first_public_key,
        first_ephemeral_public_key,
        second_peer_id,
        second_public_key,
        second_ephemeral_public_key,
        permission_context,
        crypto_suite,
    )?;
    Ok(BASE64.encode(Sha256::digest(transcript)))
}

/// Canonical, role-independent handshake transcript used for static identity
/// authentication and ephemeral key confirmation.  Peer tuples are ordered by
/// peer id so both sides serialize exactly the same bytes.
#[allow(clippy::too_many_arguments)]
pub fn relay_handshake_transcript(
    protocol_version: RelayProtocolVersion,
    endpoint: &str,
    room_id: &RelayRoomId,
    session_id: Option<&RelaySessionId>,
    first_peer_id: &RelayPeerId,
    first_static_public_key: &str,
    first_ephemeral_public_key: &str,
    second_peer_id: &RelayPeerId,
    second_static_public_key: &str,
    second_ephemeral_public_key: &str,
    permission_context: Option<&str>,
    crypto_suite: RelayCryptoSuite,
) -> VibexResult<Vec<u8>> {
    let mut peers = [
        (
            first_peer_id.as_str(),
            first_static_public_key,
            first_ephemeral_public_key,
        ),
        (
            second_peer_id.as_str(),
            second_static_public_key,
            second_ephemeral_public_key,
        ),
    ];
    peers.sort_by(|left, right| left.0.cmp(right.0));
    vibex_core::canonical_json_vec(&serde_json::json!({
        "protocolVersion": protocol_version,
        "endpoint": endpoint.trim(),
        "roomId": room_id,
        "sessionId": session_id.map(RelaySessionId::as_str).unwrap_or(""),
        "peers": [
            {
                "peerId": peers[0].0,
                "staticPublicKey": peers[0].1,
                "ephemeralPublicKey": peers[0].2,
            },
            {
                "peerId": peers[1].0,
                "staticPublicKey": peers[1].1,
                "ephemeralPublicKey": peers[1].2,
            },
        ],
        "permissionContext": permission_context.unwrap_or(""),
        "cryptoSuite": crypto_suite.as_str(),
    }))
    .map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "relay handshake transcript could not be encoded",
        )
    })
}

/// Create a static-identity HMAC proof for a handshake transcript.  The
/// transcript contains the fresh ephemeral public keys, so the static keys
/// authenticate the exchange without becoming the traffic-encryption key.
pub fn relay_handshake_authentication_tag(
    local_static: &RelayKeypair,
    remote_static_public_key_base64: &str,
    transcript: &[u8],
) -> VibexResult<String> {
    let remote = decode_public_key(remote_static_public_key_base64)?;
    let shared = local_static.secret.diffie_hellman(&remote);
    if !shared.was_contributory() {
        return Err(relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "relay static identity key agreement was not contributory",
        ));
    }
    let hk = Hkdf::<Sha256>::new(Some(b"vibex-relay-handshake-auth-v1"), shared.as_bytes());
    let mut key = [0_u8; KEY_SIZE];
    hk.expand(transcript, &mut key).map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "relay handshake authentication key derivation failed",
        )
    })?;
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key).map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "relay handshake authentication setup failed",
        )
    })?;
    mac.update(transcript);
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes()))
}

pub fn verify_relay_handshake_authentication_tag(
    local_static: &RelayKeypair,
    remote_static_public_key_base64: &str,
    transcript: &[u8],
    supplied: &str,
) -> VibexResult<()> {
    let supplied = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(supplied)
        .map_err(|_| {
            relay_error(
                RelayErrorCode::InvalidFrame,
                "relay handshake authentication proof is malformed",
            )
        })?;
    let remote = decode_public_key(remote_static_public_key_base64)?;
    let shared = local_static.secret.diffie_hellman(&remote);
    if !shared.was_contributory() {
        return Err(relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "relay static identity key agreement was not contributory",
        ));
    }
    let hk = Hkdf::<Sha256>::new(Some(b"vibex-relay-handshake-auth-v1"), shared.as_bytes());
    let mut key = [0_u8; KEY_SIZE];
    hk.expand(transcript, &mut key).map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "relay handshake authentication key derivation failed",
        )
    })?;
    let mut verifier = <Hmac<Sha256> as Mac>::new_from_slice(&key).map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "relay handshake authentication setup failed",
        )
    })?;
    verifier.update(transcript);
    verifier.verify_slice(&supplied).map_err(|_| {
        relay_error(
            RelayErrorCode::InvalidFrame,
            "relay handshake authentication proof did not match",
        )
    })
}

impl fmt::Debug for RelaySession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelaySession")
            .field("config", &self.config)
            .field("suite", &self.suite)
            .field("send_cipher", &"<redacted>")
            .field("receive_cipher", &"<redacted>")
            .field("send_key", &"<redacted>")
            .field("receive_key", &"<redacted>")
            .field("next_send_counter", &self.next_send_counter)
            .field("next_receive_counter", &self.next_receive_counter)
            .finish()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RelayVisibleFrameMetadata {
    protocol_version: RelayProtocolVersion,
    room_id: RelayRoomId,
    session_id: RelaySessionId,
    sender_peer_id: RelayPeerId,
    recipient_peer_id: RelayPeerId,
    correlation_id: Option<CorrelationId>,
    kind: RelayFrameKind,
    counter: u64,
}

fn derive_direction_key(
    shared_secret: &[u8; KEY_SIZE],
    config: &RelaySessionConfig,
    local_public_key_base64: String,
    remote_public_key_base64: &str,
    sender_peer_id: &RelayPeerId,
    endpoint: Option<&str>,
) -> VibexResult<[u8; KEY_SIZE]> {
    let salt = format!("{}:{}", config.room_id.as_str(), config.session_id.as_str());
    let mut peer_ids = [
        config.local_peer_id.as_str().to_string(),
        config.remote_peer_id.as_str().to_string(),
    ];
    peer_ids.sort();
    let mut public_keys = [
        local_public_key_base64,
        remote_public_key_base64.to_string(),
    ];
    public_keys.sort();
    let endpoint = endpoint.unwrap_or("").trim();
    let info = format!(
        "vibex-relay-e2ee-v2:{}:{}:{}:{}:{}:{}",
        peer_ids[0],
        peer_ids[1],
        public_keys[0],
        public_keys[1],
        sender_peer_id.as_str(),
        endpoint,
    );

    let hk = Hkdf::<Sha256>::new(Some(salt.as_bytes()), shared_secret);
    let mut key = [0_u8; KEY_SIZE];
    hk.expand(info.as_bytes(), &mut key).map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "failed to derive relay session key",
        )
    })?;
    Ok(key)
}

#[allow(clippy::too_many_arguments)]
fn derive_ephemeral_direction_key(
    shared_secret: &[u8; KEY_SIZE],
    config: &RelaySessionConfig,
    local_static_public_key: &str,
    remote_static_public_key: &str,
    local_ephemeral_public_key: &str,
    remote_ephemeral_public_key: &str,
    sender_peer_id: &RelayPeerId,
    endpoint: Option<&str>,
) -> VibexResult<[u8; KEY_SIZE]> {
    let salt = format!("{}:{}", config.room_id.as_str(), config.session_id.as_str());
    let mut peer_ids = [
        config.local_peer_id.as_str().to_string(),
        config.remote_peer_id.as_str().to_string(),
    ];
    peer_ids.sort();
    let mut static_keys = [
        local_static_public_key.to_string(),
        remote_static_public_key.to_string(),
    ];
    static_keys.sort();
    let mut ephemeral_keys = [
        local_ephemeral_public_key.to_string(),
        remote_ephemeral_public_key.to_string(),
    ];
    ephemeral_keys.sort();
    let info = format!(
        "vibex-relay-e2ee-v2-ephemeral:{}:{}:{}:{}:{}:{}:{}:{}:{}",
        peer_ids[0],
        peer_ids[1],
        static_keys[0],
        static_keys[1],
        ephemeral_keys[0],
        ephemeral_keys[1],
        sender_peer_id.as_str(),
        endpoint.unwrap_or("").trim(),
        config.session_id.as_str(),
    );
    let hk = Hkdf::<Sha256>::new(Some(salt.as_bytes()), shared_secret);
    let mut key = [0_u8; KEY_SIZE];
    hk.expand(info.as_bytes(), &mut key).map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "failed to derive ephemeral relay session key",
        )
    })?;
    Ok(key)
}

fn derive_legacy_session_key(
    shared_secret: &[u8; KEY_SIZE],
    config: &RelaySessionConfig,
    local_public_key_base64: String,
    remote_public_key_base64: &str,
) -> VibexResult<[u8; KEY_SIZE]> {
    let salt = format!("{}:{}", config.room_id.as_str(), config.session_id.as_str());
    let mut peer_ids = [
        config.local_peer_id.as_str().to_string(),
        config.remote_peer_id.as_str().to_string(),
    ];
    peer_ids.sort();
    let mut public_keys = [
        local_public_key_base64,
        remote_public_key_base64.to_string(),
    ];
    public_keys.sort();
    let info = format!(
        "vibex-relay-e2ee-v1:{}:{}:{}:{}",
        peer_ids[0], peer_ids[1], public_keys[0], public_keys[1]
    );
    let hk = Hkdf::<Sha256>::new(Some(salt.as_bytes()), shared_secret);
    let mut key = [0_u8; KEY_SIZE];
    hk.expand(info.as_bytes(), &mut key).map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "failed to derive legacy relay session key",
        )
    })?;
    Ok(key)
}

fn derive_nonce(key: &[u8; KEY_SIZE], counter: u64) -> VibexResult<[u8; NONCE_SIZE]> {
    let hk = Hkdf::<Sha256>::new(None, key);
    let mut nonce = [0_u8; NONCE_SIZE];
    let info = format!("vibex-relay-nonce-v1:{counter}");
    hk.expand(info.as_bytes(), &mut nonce).map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "failed to derive relay frame nonce",
        )
    })?;
    Ok(nonce)
}

fn decode_public_key(value: &str) -> VibexResult<PublicKey> {
    let bytes = BASE64.decode(value).map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "relay public key was not valid base64",
        )
    })?;
    let bytes: [u8; KEY_SIZE] = bytes.try_into().map_err(|_| {
        relay_error(
            RelayErrorCode::CryptoSetupFailed,
            "relay public key had an invalid length",
        )
    })?;
    Ok(PublicKey::from(bytes))
}

fn decode_nonce(value: &str) -> VibexResult<[u8; NONCE_SIZE]> {
    let bytes = BASE64.decode(value).map_err(|_| {
        relay_error(
            RelayErrorCode::InvalidFrame,
            "relay frame nonce was not valid base64",
        )
    })?;
    bytes.try_into().map_err(|_| {
        relay_error(
            RelayErrorCode::InvalidFrame,
            "relay frame nonce had an invalid length",
        )
    })
}

fn decode_ciphertext(value: &str) -> VibexResult<Vec<u8>> {
    BASE64.decode(value).map_err(|_| {
        relay_error(
            RelayErrorCode::InvalidFrame,
            "relay frame ciphertext was not valid base64",
        )
    })
}

fn encode_plaintext_bytes(plaintext_bytes: Vec<u8>, compress: bool) -> Vec<u8> {
    if !compress {
        return plaintext_bytes;
    }
    deflate_frame(&plaintext_bytes, PLAINTEXT_DEFLATE_MIN_BYTES).unwrap_or(plaintext_bytes)
}

fn decode_plaintext_bytes(raw: &[u8]) -> VibexResult<Vec<u8>> {
    if !is_deflate_frame(raw) {
        return Ok(raw.to_vec());
    }
    inflate_frame(raw, MAX_DECOMPRESSED_PLAINTEXT_BYTES).map_err(|error| match error {
        DeflateFrameError::Invalid => relay_error(
            RelayErrorCode::InvalidFrame,
            "compressed relay plaintext envelope could not be decoded",
        ),
        DeflateFrameError::TooLarge => relay_error(
            RelayErrorCode::InvalidFrame,
            "decompressed relay plaintext envelope exceeded size limit",
        ),
    })
}

fn encode_binary_plaintext(envelope: &[u8], bytes: &[u8]) -> VibexResult<Vec<u8>> {
    let envelope_len = u32::try_from(envelope.len()).map_err(|_| {
        relay_error(
            RelayErrorCode::InvalidFrame,
            "relay plaintext envelope is too large",
        )
    })?;
    let mut plaintext = Vec::with_capacity(5 + envelope.len() + bytes.len());
    plaintext.push(PLAINTEXT_BINARY_MAGIC);
    plaintext.extend_from_slice(&envelope_len.to_be_bytes());
    plaintext.extend_from_slice(envelope);
    plaintext.extend_from_slice(bytes);
    Ok(plaintext)
}

/// Splits a binary plaintext into its envelope and payload; a JSON plaintext
/// is all envelope.
fn split_binary_plaintext(plaintext: Vec<u8>) -> VibexResult<(Vec<u8>, Option<Vec<u8>>)> {
    if plaintext.first() != Some(&PLAINTEXT_BINARY_MAGIC) {
        return Ok((plaintext, None));
    }
    let invalid = || {
        relay_error(
            RelayErrorCode::InvalidFrame,
            "relay binary plaintext was malformed",
        )
    };
    let length: [u8; 4] = plaintext
        .get(1..5)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(invalid)?;
    let envelope_end = 5usize
        .checked_add(u32::from_be_bytes(length) as usize)
        .filter(|end| *end <= plaintext.len())
        .ok_or_else(invalid)?;
    let envelope = plaintext[5..envelope_end].to_vec();
    let mut payload = plaintext;
    payload.drain(..envelope_end);
    Ok((envelope, Some(payload)))
}

fn associated_data(metadata: &RelayVisibleFrameMetadata) -> VibexResult<Vec<u8>> {
    serde_json::to_vec(metadata).map_err(|_| {
        relay_error(
            RelayErrorCode::InvalidFrame,
            "failed to serialize relay associated data",
        )
    })
}

fn relay_error(code: RelayErrorCode, message: impl Into<String>) -> VibexError {
    VibexError::new(ErrorCategory::Remote, code.as_str(), message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vibex_core::{RemoteOperationKind, RemoteRequestEnvelope};

    fn session_pair() -> (RelaySession, RelaySession) {
        let pc_keypair = RelayKeypair::from_private_key_bytes([7_u8; KEY_SIZE]);
        let phone_keypair = RelayKeypair::from_private_key_bytes([9_u8; KEY_SIZE]);
        let room_id = RelayRoomId::new();
        let session_id = RelaySessionId::new();
        let pc_peer_id = RelayPeerId::new();
        let phone_peer_id = RelayPeerId::new();

        let pc = RelaySession::establish(
            &pc_keypair,
            &phone_keypair.public_key_base64(),
            RelaySessionConfig {
                room_id: room_id.clone(),
                session_id: session_id.clone(),
                local_peer_id: pc_peer_id.clone(),
                remote_peer_id: phone_peer_id.clone(),
            },
        )
        .unwrap();
        let phone = RelaySession::establish(
            &phone_keypair,
            &pc_keypair.public_key_base64(),
            RelaySessionConfig {
                room_id,
                session_id,
                local_peer_id: phone_peer_id,
                remote_peer_id: pc_peer_id,
            },
        )
        .unwrap();

        (pc, phone)
    }

    fn sample_business_payload() -> JsonValue {
        serde_json::to_value(
            RemoteRequestEnvelope::new(RemoteOperationKind::AgentSession).with_payload(json!({
                "auth": {
                    "authToken": "secret-auth-token",
                    "deviceId": "device_00000000000000000000000000000000"
                },
                "prompt": "sample prompt body",
                "path": "src/secret.rs"
            })),
        )
        .unwrap()
    }

    #[test]
    fn encrypts_and_decrypts_remote_business_envelope_without_plaintext_leak() {
        let (mut pc, mut phone) = session_pair();
        let correlation_id = CorrelationId::new();
        let frame = phone
            .seal_json(
                RelayFrameKind::Command,
                Some(correlation_id.clone()),
                sample_business_payload(),
            )
            .unwrap();

        let serialized = serde_json::to_string(&frame).unwrap();
        let debug = format!("{frame:?}");

        assert_eq!(frame.correlation_id, Some(correlation_id.clone()));
        assert!(!serialized.contains("sample prompt body"));
        assert!(!serialized.contains("secret-auth-token"));
        assert!(!serialized.contains("src/secret.rs"));
        assert!(!debug.contains(&frame.ciphertext));

        let opened = pc.open_json(&frame).unwrap();
        assert_eq!(opened.kind, RelayFrameKind::Command);
        assert_eq!(opened.correlation_id, Some(correlation_id));
        assert_eq!(
            opened.business_payload_json["payload"]["prompt"],
            "sample prompt body"
        );
    }

    #[test]
    fn rejects_tampered_ciphertext() {
        let (mut pc, mut phone) = session_pair();
        let mut frame = phone
            .seal_json(RelayFrameKind::Command, None, sample_business_payload())
            .unwrap();
        let replacement = if frame.ciphertext.starts_with('A') {
            "B"
        } else {
            "A"
        };
        frame.ciphertext.replace_range(0..1, replacement);

        let err = pc.open_json(&frame).unwrap_err();

        assert_eq!(err.code, RelayErrorCode::DecryptFailed.as_str());
        assert!(!err.message.contains("sample prompt body"));
    }

    #[test]
    fn rejects_wrong_key() {
        let (pc, mut phone) = session_pair();
        let frame = phone
            .seal_json(RelayFrameKind::Command, None, sample_business_payload())
            .unwrap();

        let wrong_keypair = RelayKeypair::from_private_key_bytes([11_u8; KEY_SIZE]);
        let phone_keypair = RelayKeypair::from_private_key_bytes([9_u8; KEY_SIZE]);
        let mut wrong_pc = RelaySession::establish(
            &wrong_keypair,
            &phone_keypair.public_key_base64(),
            pc.config.clone(),
        )
        .unwrap();

        let err = wrong_pc.open_json(&frame).unwrap_err();

        assert_eq!(err.code, RelayErrorCode::DecryptFailed.as_str());
    }

    #[test]
    fn rejects_wrong_room_or_session() {
        let (_pc, mut phone) = session_pair();
        let frame = phone
            .seal_json(RelayFrameKind::Command, None, sample_business_payload())
            .unwrap();

        let pc_keypair = RelayKeypair::from_private_key_bytes([7_u8; KEY_SIZE]);
        let phone_keypair = RelayKeypair::from_private_key_bytes([9_u8; KEY_SIZE]);
        let mut wrong_pc = RelaySession::establish(
            &pc_keypair,
            &phone_keypair.public_key_base64(),
            RelaySessionConfig {
                room_id: RelayRoomId::new(),
                session_id: frame.session_id.clone(),
                local_peer_id: frame.recipient_peer_id.clone(),
                remote_peer_id: frame.sender_peer_id.clone(),
            },
        )
        .unwrap();

        let err = wrong_pc.open_json(&frame).unwrap_err();

        assert_eq!(err.code, RelayErrorCode::InvalidRoom.as_str());
    }

    #[test]
    fn rejects_replayed_frame() {
        let (mut pc, mut phone) = session_pair();
        let frame = phone
            .seal_json(RelayFrameKind::Command, None, sample_business_payload())
            .unwrap();

        pc.open_json(&frame).unwrap();
        let err = pc.open_json(&frame).unwrap_err();

        assert_eq!(err.code, RelayErrorCode::ReplayDetected.as_str());
    }

    #[test]
    fn rejects_out_of_order_frame() {
        let (mut pc, mut phone) = session_pair();
        let _first = phone
            .seal_json(RelayFrameKind::Command, None, sample_business_payload())
            .unwrap();
        let second = phone
            .seal_json(RelayFrameKind::Command, None, sample_business_payload())
            .unwrap();

        let err = pc.open_json(&second).unwrap_err();

        assert_eq!(err.code, RelayErrorCode::FrameOutOfOrder.as_str());
    }

    #[test]
    fn authenticated_ephemerals_reject_tamper_and_reconnects_derive_fresh_direction_keys() {
        let pc_static = RelayKeypair::from_private_key_bytes([31_u8; KEY_SIZE]);
        let device_static = RelayKeypair::from_private_key_bytes([37_u8; KEY_SIZE]);
        let room_id = RelayRoomId::new();
        let pc_peer_id = RelayPeerId::new();
        let device_peer_id = RelayPeerId::new();
        let device_ephemeral = RelayKeypair::from_private_key_bytes([41_u8; KEY_SIZE]);
        let pc_ephemeral = RelayKeypair::from_private_key_bytes([43_u8; KEY_SIZE]);
        let first_session_id = RelaySessionId::new();
        let hello_transcript = relay_handshake_transcript(
            RelayProtocolVersion::foundation(),
            "https://relay.example.test",
            &room_id,
            None,
            &device_peer_id,
            &device_static.public_key_base64(),
            &device_ephemeral.public_key_base64(),
            &pc_peer_id,
            &pc_static.public_key_base64(),
            "",
            Some("permission-context"),
            RelayCryptoSuite::DirectionalV2,
        )
        .unwrap();
        let proof = relay_handshake_authentication_tag(
            &device_static,
            &pc_static.public_key_base64(),
            &hello_transcript,
        )
        .unwrap();
        verify_relay_handshake_authentication_tag(
            &pc_static,
            &device_static.public_key_base64(),
            &hello_transcript,
            &proof,
        )
        .unwrap();

        let tampered_transcript = relay_handshake_transcript(
            RelayProtocolVersion::foundation(),
            "https://relay.example.test",
            &room_id,
            None,
            &device_peer_id,
            &device_static.public_key_base64(),
            &device_ephemeral.public_key_base64(),
            &pc_peer_id,
            &pc_static.public_key_base64(),
            "",
            Some("permission-context-tampered"),
            RelayCryptoSuite::DirectionalV2,
        )
        .unwrap();
        let err = verify_relay_handshake_authentication_tag(
            &pc_static,
            &device_static.public_key_base64(),
            &tampered_transcript,
            &proof,
        )
        .unwrap_err();
        assert_eq!(err.code, RelayErrorCode::InvalidFrame.as_str());

        let first_pc = RelaySession::establish_with_ephemeral(
            &pc_ephemeral,
            &device_ephemeral.public_key_base64(),
            RelaySessionConfig {
                room_id: room_id.clone(),
                session_id: first_session_id.clone(),
                local_peer_id: pc_peer_id.clone(),
                remote_peer_id: device_peer_id.clone(),
            },
            Some("https://relay.example.test"),
            &pc_static.public_key_base64(),
            &device_static.public_key_base64(),
        )
        .unwrap();
        let first_device = RelaySession::establish_with_ephemeral(
            &device_ephemeral,
            &pc_ephemeral.public_key_base64(),
            RelaySessionConfig {
                room_id: room_id.clone(),
                session_id: first_session_id,
                local_peer_id: device_peer_id.clone(),
                remote_peer_id: pc_peer_id.clone(),
            },
            Some("https://relay.example.test"),
            &device_static.public_key_base64(),
            &pc_static.public_key_base64(),
        )
        .unwrap();
        assert_eq!(first_pc.send_key, first_device.receive_key);
        assert_eq!(first_pc.receive_key, first_device.send_key);

        let reconnect_pc_ephemeral = RelayKeypair::from_private_key_bytes([47_u8; KEY_SIZE]);
        let reconnect_device_ephemeral = RelayKeypair::from_private_key_bytes([53_u8; KEY_SIZE]);
        let reconnect_pc = RelaySession::establish_with_ephemeral(
            &reconnect_pc_ephemeral,
            &reconnect_device_ephemeral.public_key_base64(),
            RelaySessionConfig {
                room_id,
                session_id: RelaySessionId::new(),
                local_peer_id: pc_peer_id,
                remote_peer_id: device_peer_id,
            },
            Some("https://relay.example.test"),
            &pc_static.public_key_base64(),
            &device_static.public_key_base64(),
        )
        .unwrap();
        assert_ne!(first_pc.send_key, reconnect_pc.send_key);
        assert_ne!(first_pc.receive_key, reconnect_pc.receive_key);
    }

    #[test]
    fn redacts_secrets_from_debug_output() {
        let keypair = RelayKeypair::generate();
        let (pc, _phone) = session_pair();
        let private_key_marker = BASE64.encode([7_u8; KEY_SIZE]);

        assert!(!format!("{keypair:?}").contains(&private_key_marker));
        assert!(!format!("{pc:?}").contains("XChaCha20Poly1305"));
        assert!(format!("{pc:?}").contains("<redacted>"));
    }

    #[test]
    fn compresses_large_plaintexts_when_enabled_and_stays_backwards_compatible() {
        let (mut pc_plain, mut phone_plain) = session_pair();
        let (mut pc_compressed, mut phone_compressed) = session_pair();
        pc_compressed.set_compress_outbound(true);

        let large_payload = serde_json::json!({
            "kind": "timeline_page",
            "items": (0..64).map(|i| serde_json::json!({
                "sequence": i,
                "kind": "tool_call",
                "summary": "Read file crates/desktop-runtime/src/relay.rs",
                "text": "repeated timeline reasoning text ".repeat(16),
            })).collect::<Vec<_>>(),
        });

        let uncompressed_frame = pc_plain
            .seal_json(RelayFrameKind::Response, None, large_payload.clone())
            .unwrap();
        let compressed_frame = pc_compressed
            .seal_json(RelayFrameKind::Response, None, large_payload.clone())
            .unwrap();

        assert!(
            compressed_frame.ciphertext.len() * 4 < uncompressed_frame.ciphertext.len(),
            "expected deflate compression to shrink repetitive JSON by >4x: compressed={} uncompressed={}",
            compressed_frame.ciphertext.len(),
            uncompressed_frame.ciphertext.len()
        );

        let opened_plain = phone_plain.open_json(&uncompressed_frame).unwrap();
        let opened_compressed = phone_compressed.open_json(&compressed_frame).unwrap();
        assert_eq!(opened_plain.business_payload_json, large_payload);
        assert_eq!(opened_compressed.business_payload_json, large_payload);
    }

    #[test]
    fn skips_compression_for_small_frames_and_rejects_oversized_deflate_payloads() {
        let small = serde_json::to_vec(&serde_json::json!({"ok": true})).unwrap();
        let encoded = encode_plaintext_bytes(small.clone(), true);
        assert_eq!(encoded, small);

        // Build a zip-bomb payload that expands past MAX_DECOMPRESSED_PLAINTEXT_BYTES.
        let mut encoder = DeflateEncoder::new(vec![DEFLATE_FRAME_MAGIC], Compression::best());
        let zeros = vec![b'a'; 64 * 1024];
        for _ in 0..=(MAX_DECOMPRESSED_PLAINTEXT_BYTES / zeros.len()) {
            encoder.write_all(&zeros).unwrap();
        }
        let bomb = encoder.finish().unwrap();
        let err = decode_plaintext_bytes(&bomb).unwrap_err();
        assert_eq!(err.code, RelayErrorCode::InvalidFrame.as_str());
    }

    /// Bytes deflate cannot shrink (xorshift output).
    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect()
    }

    #[test]
    fn deflate_frames_round_trip_above_the_threshold_only_when_smaller() {
        let json = serde_json::to_vec(&serde_json::json!({
            "items": (0..32).map(|i| serde_json::json!({"sequence": i, "text": "the same words again"}))
                .collect::<Vec<_>>(),
        }))
        .unwrap();
        let frame = deflate_frame(&json, 1024).expect("repetitive JSON compresses");
        assert!(is_deflate_frame(&frame));
        assert!(frame.len() * 3 < json.len());
        assert_eq!(inflate_frame(&frame, json.len()).unwrap(), json);

        // Under the threshold nothing is compressed.
        assert_eq!(deflate_frame(&json[..1023], 1024), None);
        // Bytes deflate cannot shrink stay as they are.
        assert_eq!(deflate_frame(&noise(4096), 1024), None);
        // JSON and Remote v2 binary frames are never mistaken for one.
        assert!(!is_deflate_frame(b"{}"));
        assert!(!is_deflate_frame(b"VBX2"));
        assert_eq!(inflate_frame(b"{}", 1024), Err(DeflateFrameError::Invalid));
        assert_eq!(
            inflate_frame(&[DEFLATE_FRAME_MAGIC, 0xff, 0xff], 1024),
            Err(DeflateFrameError::Invalid)
        );
    }

    #[test]
    fn inflating_past_the_limit_is_refused() {
        let zeros = vec![0_u8; 1024 * 1024];
        let bomb = deflate_frame(&zeros, 0).unwrap();
        assert!(bomb.len() * 64 < zeros.len(), "bomb={}", bomb.len());
        assert_eq!(
            inflate_frame(&bomb, zeros.len() - 1),
            Err(DeflateFrameError::TooLarge)
        );
        assert_eq!(
            inflate_frame(&bomb, zeros.len()).unwrap().len(),
            zeros.len()
        );
    }

    #[test]
    fn binary_plaintexts_carry_raw_bytes_only_when_enabled() {
        let bytes = noise(48 * 1024);

        // Default: the base64url envelope every peer understands.
        let (mut pc, mut phone) = session_pair();
        let legacy = pc.seal_binary(RelayFrameKind::Event, None, &bytes).unwrap();
        let opened = phone.open_frame(&legacy).unwrap();
        assert_eq!(opened.binary, None);
        assert_eq!(
            opened.envelope.business_payload_json["encoding"],
            "remote_binary_base64url"
        );

        // `relay_binary_v1`: raw bytes after the envelope, with or without
        // deflate on the plaintext.
        for compress in [false, true] {
            let (mut pc, mut phone) = session_pair();
            pc.set_compress_outbound(compress);
            pc.set_binary_outbound(true);
            let raw = pc.seal_binary(RelayFrameKind::Event, None, &bytes).unwrap();
            assert!(
                raw.ciphertext.len() * 4 < legacy.ciphertext.len() * 3 + 4096,
                "raw={} legacy={}",
                raw.ciphertext.len(),
                legacy.ciphertext.len()
            );
            let followup = pc
                .seal_json(
                    RelayFrameKind::Response,
                    None,
                    serde_json::json!({"ok": true}),
                )
                .unwrap();
            let opened = phone.open_frame(&raw).unwrap();
            assert_eq!(opened.binary.as_deref(), Some(bytes.as_slice()));
            assert_eq!(opened.envelope.counter, raw.counter);
            // The counter moved on: the next JSON frame opens in order.
            assert_eq!(
                phone.open_json(&followup).unwrap().business_payload_json,
                serde_json::json!({"ok": true})
            );
        }

        // Compressible bytes (terminal output) still shrink under deflate.
        let (mut pc, mut phone) = session_pair();
        pc.set_compress_outbound(true);
        pc.set_binary_outbound(true);
        let text = b"cargo test --workspace\n".repeat(2048);
        let frame = pc.seal_binary(RelayFrameKind::Event, None, &text).unwrap();
        assert!(frame.ciphertext.len() * 10 < text.len());
        assert_eq!(phone.open_frame(&frame).unwrap().binary.unwrap(), text);

        // `open_json` refuses a binary plaintext instead of dropping its bytes.
        let (mut pc, mut phone) = session_pair();
        pc.set_binary_outbound(true);
        let frame = pc
            .seal_binary(RelayFrameKind::Event, None, b"VBX2")
            .unwrap();
        assert_eq!(
            phone.open_json(&frame).unwrap_err().code,
            RelayErrorCode::InvalidFrame.as_str()
        );
    }

    /// A frame its caller marks as not compressible (it carries a secret) is
    /// sealed uncompressed even with `plaintext_deflate_v1` on; one marked
    /// compressible is deflated as `seal_json` deflates every frame.
    #[test]
    fn frames_marked_not_compressible_are_sealed_uncompressed() {
        let payload = serde_json::json!({
            "secret": "token-value",
            "items": vec!["the same timeline text again"; 64],
        });
        let (mut pc, mut phone) = session_pair();
        pc.set_compress_outbound(true);
        let compressed = pc
            .seal_json_with(RelayFrameKind::Response, None, payload.clone(), true)
            .unwrap();
        let plain = pc
            .seal_json_with(RelayFrameKind::Response, None, payload.clone(), false)
            .unwrap();
        let default = pc
            .seal_json(RelayFrameKind::Response, None, payload.clone())
            .unwrap();
        assert!(
            compressed.ciphertext.len() * 4 < plain.ciphertext.len(),
            "compressed={} plain={}",
            compressed.ciphertext.len(),
            plain.ciphertext.len()
        );
        assert_eq!(default.ciphertext.len(), compressed.ciphertext.len());
        for frame in [&compressed, &plain, &default] {
            assert_eq!(
                phone.open_json(frame).unwrap().business_payload_json,
                payload
            );
        }

        // Without `plaintext_deflate_v1` nothing is compressed either way.
        let (mut pc, _) = session_pair();
        let off = pc
            .seal_json_with(RelayFrameKind::Response, None, payload.clone(), true)
            .unwrap();
        assert_eq!(off.ciphertext.len(), plain.ciphertext.len());
    }

    #[test]
    fn malformed_binary_plaintexts_are_rejected() {
        assert!(split_binary_plaintext(vec![PLAINTEXT_BINARY_MAGIC, 0, 0]).is_err());
        assert!(
            split_binary_plaintext(vec![PLAINTEXT_BINARY_MAGIC, 0, 0, 0, 9, b'{', b'}']).is_err()
        );
        let (envelope, payload) =
            split_binary_plaintext(vec![PLAINTEXT_BINARY_MAGIC, 0, 0, 0, 2, b'{', b'}', 7])
                .unwrap();
        assert_eq!(envelope, b"{}");
        assert_eq!(payload, Some(vec![7]));
        let (envelope, payload) = split_binary_plaintext(b"{}".to_vec()).unwrap();
        assert_eq!(envelope, b"{}");
        assert_eq!(payload, None);
    }
}
