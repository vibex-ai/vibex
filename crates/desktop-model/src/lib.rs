//! Framework-neutral desktop view models and persistence contracts.
//!
//! This crate deliberately has no GPUI, Tauri, Tokio, database, or native
//! surface dependency. Callers inject time and identifiers at reducer edges.

mod agent_ordering;
mod agent_workbench;
mod bot;
mod browser;
mod composer;
mod computer;
mod content_preview;
mod diff;
mod editor;
mod file_tree;
mod git_workbench;
mod helper_ai;
mod management;
mod navigation;
mod phone;
mod polling;
mod preview;
mod projection;
mod query;
mod runtime;
mod session_group;
mod sidebar_organization;
mod sidebar_sync;
mod speech;
mod theme_selection;
mod timeline;
mod ui_state;
mod worktree_session;

pub use agent_ordering::*;
pub use agent_workbench::*;
pub use bot::*;
pub use browser::*;
pub use composer::*;
pub use computer::*;
pub use content_preview::*;
pub use diff::*;
pub use editor::*;
pub use file_tree::*;
pub use git_workbench::*;
pub use helper_ai::*;
pub use management::*;
pub use navigation::*;
pub use phone::*;
pub use polling::*;
pub use preview::*;
pub use projection::*;
pub use query::*;
pub use runtime::*;
pub use session_group::*;
pub use sidebar_organization::*;
pub use sidebar_sync::*;
pub use speech::*;
pub use theme_selection::*;
pub use timeline::*;
pub use ui_state::*;
pub use worktree_session::*;
