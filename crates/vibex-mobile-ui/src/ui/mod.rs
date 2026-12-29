//! The app's styled controls.
//!
//! `nsh_base` gives behavior and no look. Every control the screens use is
//! wrapped exactly once here, takes a variant or a size rather than a color or
//! a radius, and reads its colors from [`crate::theme`]. A screen imports from
//! this module, never from `nsh_base`'s controls directly, so a new look is a
//! change here and nowhere else.

pub mod action;
pub mod activity;
pub mod brand;
pub mod compose;
pub mod field;
pub mod inline_token;
pub mod markdown;
pub mod menu;
pub mod notification_setup_sheet;
pub mod reply_cards;
pub mod sheet;
pub mod smart_card;
pub mod surface;
pub mod toast;
pub mod whats_new_sheet;
