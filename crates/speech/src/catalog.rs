//! Pinned offline speech-to-text model catalog, Silero VAD v6.2 helper,
//! and prebuilt `transcribe.cpp` v0.6.0 native runtime manifests.
//!
//! All artifacts carry exact byte lengths and SHA-256 digests so downloads
//! from GitHub Releases / HuggingFace (or an optional `HF_ENDPOINT` mirror)
//! are deterministically verified before execution.

use serde::{Deserialize, Serialize};

pub const TRANSCRIBE_ENGINE_VERSION: &str = "0.6.0";
pub const DEFAULT_MODEL_ID: &str = "sensevoice-small";
pub const DEFAULT_HF_BASE_URL: &str = "https://huggingface.co";

/// Pinned single-file GGUF ASR model entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeechModelCatalogEntry {
    pub id: String,
    pub name: String,
    pub description_en: String,
    pub description_zh: String,
    pub repository: String,
    pub revision: String,
    pub filename: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub license: String,
    pub languages: Vec<String>,
    pub recommended: bool,
    pub supports_streaming: bool,
}

impl SpeechModelCatalogEntry {
    /// Builds the pinned HuggingFace download URL (honoring optional `HF_ENDPOINT` mirror).
    pub fn download_url(&self) -> String {
        hf_resolve_url(&self.repository, &self.revision, &self.filename)
    }
}

/// Pinned Silero VAD v6.2 helper GGUF (MIT, 1.24 MB, 16 kHz / 512-sample frames).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SileroVadArtifact {
    pub repository: &'static str,
    pub revision: &'static str,
    pub filename: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

impl SileroVadArtifact {
    pub fn download_url(&self) -> String {
        hf_resolve_url(self.repository, self.revision, self.filename)
    }
}

pub const SILERO_VAD_ARTIFACT: SileroVadArtifact = SileroVadArtifact {
    repository: "handy-computer/silero-vad-v6.2-gguf",
    revision: "97bbd75179f535e4708bccdf61e9278b8b60dfc7",
    filename: "silero-vad-v6.2-F32.gguf",
    size_bytes: 1_241_056,
    sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
};

/// Pinned prebuilt `transcribe.cpp` v0.6.0 native runtime archive for one host target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TranscribeRuntimeArtifact {
    pub target_key: &'static str,
    pub version: &'static str,
    pub archive_name: &'static str,
    pub library_filename: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
    pub download_url: &'static str,
}

pub const RUNTIME_ARTIFACTS: &[TranscribeRuntimeArtifact] = &[
    TranscribeRuntimeArtifact {
        target_key: "linux-x86_64",
        version: TRANSCRIBE_ENGINE_VERSION,
        archive_name: "transcribe-native-0.6.0-linux-x86_64-cpu-vulkan.tar.gz",
        library_filename: "libtranscribe.so",
        size_bytes: 22_614_272,
        sha256: "6c5825c73f98f7413c66450fabb31e9c3213434f9491356aa78e09ea8964da6d",
        download_url: "https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-linux-x86_64-cpu-vulkan.tar.gz",
    },
    TranscribeRuntimeArtifact {
        target_key: "linux-aarch64",
        version: TRANSCRIBE_ENGINE_VERSION,
        archive_name: "transcribe-native-0.6.0-linux-aarch64-cpu-vulkan.tar.gz",
        library_filename: "libtranscribe.so",
        size_bytes: 18_271_700,
        sha256: "22f68478b923c78cb3a9bd2e7a014dc3f978397db81cffc379d47c53299184f4",
        download_url: "https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-linux-aarch64-cpu-vulkan.tar.gz",
    },
    TranscribeRuntimeArtifact {
        target_key: "macos-aarch64",
        version: TRANSCRIBE_ENGINE_VERSION,
        archive_name: "transcribe-native-0.6.0-macos-arm64-metal.tar.gz",
        library_filename: "libtranscribe.dylib",
        size_bytes: 2_823_711,
        sha256: "fd0449374270bf29e38669dbb503d9ab646b0ee6f04a6fff208f2e76c41bde2a",
        download_url: "https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-macos-arm64-metal.tar.gz",
    },
    TranscribeRuntimeArtifact {
        target_key: "macos-x86_64",
        version: TRANSCRIBE_ENGINE_VERSION,
        archive_name: "transcribe-native-0.6.0-macos-x86_64-cpu.tar.gz",
        library_filename: "libtranscribe.dylib",
        size_bytes: 1_913_238,
        sha256: "0b5382a82b973c6d2bed58a6fb309af0eb863fc3296a220d5f548dc2c7c3967f",
        download_url: "https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-macos-x86_64-cpu.tar.gz",
    },
    TranscribeRuntimeArtifact {
        target_key: "windows-x86_64",
        version: TRANSCRIBE_ENGINE_VERSION,
        archive_name: "transcribe-native-0.6.0-windows-x86_64-cpu-vulkan.tar.gz",
        library_filename: "transcribe.dll",
        size_bytes: 18_044_508,
        sha256: "d30604227513b5b6545544940806379b5d4e2349efd47265d4db6611cdab453f",
        download_url: "https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-windows-x86_64-cpu-vulkan.tar.gz",
    },
];

/// Returns the prebuilt `transcribe.cpp` runtime artifact matching the current host OS/arch.
pub fn current_host_runtime_artifact() -> Option<&'static TranscribeRuntimeArtifact> {
    let key = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("macos", "aarch64") => "macos-aarch64",
        ("macos", "x86_64") => "macos-x86_64",
        ("windows", "x86_64") => "windows-x86_64",
        _ => return None,
    };
    RUNTIME_ARTIFACTS.iter().find(|a| a.target_key == key)
}

/// Curated built-in single-file GGUF speech recognition models.
pub fn curated_speech_models() -> Vec<SpeechModelCatalogEntry> {
    vec![
        SpeechModelCatalogEntry {
            id: "sensevoice-small".to_string(),
            name: "SenseVoice Small".to_string(),
            description_en:
                "Fast & accurate Chinese/English/Japanese/Korean (253 MB, CPU 1.5s/30s)".to_string(),
            description_zh: "中英日韩极速高精度首选（253 MB，CPU 30s 音频仅 1.5s）".to_string(),
            repository: "handy-computer/SenseVoiceSmall-gguf".to_string(),
            revision: "4a08b8e900b38a977e32eb08d5d0697d6e72ba04".to_string(),
            filename: "SenseVoiceSmall-Q8_0.gguf".to_string(),
            size_bytes: 252_684_608,
            sha256: "6c759ee4c9748c9b3f7a5a60ca74f0f7e685fb9d45d1378fce7cfd62f59adf29".to_string(),
            license: "MIT".to_string(),
            languages: vec![
                "zh".to_string(),
                "yue".to_string(),
                "en".to_string(),
                "ja".to_string(),
                "ko".to_string(),
            ],
            recommended: true,
            supports_streaming: false,
        },
        SpeechModelCatalogEntry {
            id: "qwen3-asr-0.6b".to_string(),
            name: "Qwen3-ASR 0.6B".to_string(),
            description_en: "Higher accuracy across 30+ languages (850 MB, Apache-2.0)".to_string(),
            description_zh: "更高精度多语种识别，支持 30+ 语言（850 MB，Apache-2.0）".to_string(),
            repository: "handy-computer/Qwen3-ASR-0.6B-gguf".to_string(),
            revision: "e4e16599b900eb0cb36e524514756bb92eb092b7".to_string(),
            filename: "Qwen3-ASR-0.6B-Q8_0.gguf".to_string(),
            size_bytes: 850_423_456,
            sha256: "f081b2d5e23bd669d92cc331d722a8a0681943b8e6f34b48996fd5c319b5acd8".to_string(),
            license: "Apache-2.0".to_string(),
            languages: vec![
                "zh".to_string(),
                "en".to_string(),
                "yue".to_string(),
                "ja".to_string(),
                "ko".to_string(),
                "de".to_string(),
                "fr".to_string(),
                "es".to_string(),
                "pt".to_string(),
                "ru".to_string(),
            ],
            recommended: false,
            supports_streaming: false,
        },
        SpeechModelCatalogEntry {
            id: "parakeet-unified-en-0.6b".to_string(),
            name: "Parakeet Unified English 0.6B".to_string(),
            description_en: "Best all-around streaming English dictation (731 MB)".to_string(),
            description_zh: "英文极速流式听写首选（731 MB）".to_string(),
            repository: "handy-computer/parakeet-unified-en-0.6b-gguf".to_string(),
            revision: "7e948f21b7bdbac698d3318db9d350f1096f3b6c".to_string(),
            filename: "parakeet-unified-en-0.6b-Q8_0.gguf".to_string(),
            size_bytes: 731_357_568,
            sha256: "4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795".to_string(),
            license: "NVIDIA-Open".to_string(),
            languages: vec!["en".to_string()],
            recommended: false,
            supports_streaming: true,
        },
        SpeechModelCatalogEntry {
            id: "whisper-small".to_string(),
            name: "Whisper Small".to_string(),
            description_en: "Broad 99-language fallback model (270 MB, Apache-2.0)".to_string(),
            description_zh: "覆盖 99 种语言的轻量通用模型（270 MB，Apache-2.0）".to_string(),
            repository: "handy-computer/whisper-small-gguf".to_string(),
            revision: "c0214bd34be9296695486f838e0142f900803159".to_string(),
            filename: "whisper-small-Q8_0.gguf".to_string(),
            size_bytes: 269_751_136,
            sha256: "9b9c8811bbcc82a7766f0fb0925614bdacb0923b2cc630daeac17108b655b860".to_string(),
            license: "Apache-2.0".to_string(),
            languages: vec![
                "zh".to_string(),
                "en".to_string(),
                "ja".to_string(),
                "ko".to_string(),
            ],
            recommended: false,
            supports_streaming: false,
        },
    ]
}

pub fn find_speech_model(id: &str) -> Option<SpeechModelCatalogEntry> {
    let trimmed = id.trim();
    curated_speech_models()
        .into_iter()
        .find(|m| m.id == trimmed || m.filename == trimmed)
}

pub fn hf_resolve_url(repository: &str, revision: &str, filename: &str) -> String {
    let base = std::env::var("HF_ENDPOINT")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_HF_BASE_URL.to_string());
    format!("{base}/{repository}/resolve/{revision}/{filename}?download=true")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_catalog_has_valid_pinned_sha256_and_default_model() {
        let models = curated_speech_models();
        assert!(models.len() >= 4);
        assert!(find_speech_model(DEFAULT_MODEL_ID).is_some());
        for m in &models {
            assert_eq!(
                m.revision.len(),
                40,
                "model {} revision must be 40-char git SHA",
                m.id
            );
            assert_eq!(
                m.sha256.len(),
                64,
                "model {} sha256 must be 64 hex chars",
                m.id
            );
            assert!(m.size_bytes > 0);
            assert!(m.download_url().contains(&m.filename));
        }
        assert_eq!(SILERO_VAD_ARTIFACT.sha256.len(), 64);
        for rt in RUNTIME_ARTIFACTS {
            assert_eq!(rt.sha256.len(), 64);
            assert!(rt.download_url.starts_with("https://github.com/"));
        }
    }
}
