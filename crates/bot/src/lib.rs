//! Vibex Bot domain services: templates, isolated home filesystem, bounded
//! Markdown memory with redaction & undo journal, provenance envelopes,
//! prompt assembly, and tool-verified First Look state.

pub mod first_look;
pub mod home_fs;
pub mod memory;
pub mod prompt;
pub mod provenance;
pub mod redaction;
pub mod templates;

pub use first_look::{FirstLookTracker, VerifiedCheckOutcome};
pub use home_fs::{BotHomeFs, BotHomePaths, branch_to_bot_name, sha256_hex, slugify_bot_name};
pub use memory::{BotMemoryService, MemoryDelta, MemorySaveRequest, MemoryTurnBaseline};
pub use prompt::{AssembledBotPrompt, BotPromptBuilder, BotPromptContext};
pub use provenance::{ProvenanceEnvelope, ProvenancePolicy};
pub use redaction::{RedactionResult, redact_secrets};
pub use templates::{BotTemplateSpec, bot_template_spec, bot_templates};
