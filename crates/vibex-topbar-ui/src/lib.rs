//! Native Shell (`nsh`) UI crate for Vibex desktop topbar lightweight surfaces:
//!
//! 1. **Global Search** ([`GlobalSearchRoot`])
//! 2. **Remote Instances / Runtime Manager** ([`RuntimeManagerRoot`])
//! 3. **Mobile Device Pairing & Paired Devices** ([`MobilePairingRoot`])
//!
//! All three surfaces strictly follow the borderless tonal color-block design
//! system, own zero GPUI/runtime dependencies, and react live to desktop theme,
//! typography, font-family, font-scale, and 10-language locale changes.

pub mod controls;
pub mod home_conflict;
pub mod icons;
pub mod mobile_pairing;
pub mod runtime_manager;
pub mod search;
pub mod theme;

pub use crate::{
    home_conflict::{
        SshHomeConflictBridge, SshHomeConflictCommand, SshHomeConflictRoot, SshHomeConflictSnapshot,
    },
    mobile_pairing::{
        ConnectionEntryItem, LanPairingRequestItem, LanPairingWindowSnapshot,
        MobileConnectionEntryKind, MobilePairingBridge, MobilePairingCommand, MobilePairingPage,
        MobilePairingPermission, MobilePairingRoot, MobilePairingSnapshot, PairedDeviceItem,
        PairedDeviceKind, PairingOfferSnapshot, PairingOfferTransportOption, PairingTone,
        QrCodeMatrix,
    },
    runtime_manager::{
        RuntimeDetailSnapshot, RuntimeHomeConflictPolicyKind, RuntimeListItem,
        RuntimeMacosLifecycleKind, RuntimeManagerBridge, RuntimeManagerCommand, RuntimeManagerRoot,
        RuntimeManagerSnapshot, RuntimeManagerStageKind, RuntimeOsKind, RuntimeScopeKind,
        RuntimeTechDetailItem, RuntimeTone, RuntimeUpgradePolicyKind,
    },
    search::{
        GlobalSearchBridge, GlobalSearchCommand, GlobalSearchEntry, GlobalSearchHostFilter,
        GlobalSearchLabels, GlobalSearchRoot, GlobalSearchScope, GlobalSearchSection,
        GlobalSearchSnapshot,
    },
    theme::{ThemeRgba, TopbarAppearance, TopbarLocale, TopbarTheme, TopbarThemePalette},
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borderless_color_block_design_has_no_ui_borders() {
        let forbidden = [
            ".border(",
            ".border_1(",
            ".border_t(",
            ".border_b(",
            ".border_l(",
            ".border_r(",
            ".border_color(",
        ];
        for (name, source) in [
            ("controls.rs", include_str!("controls.rs")),
            ("home_conflict.rs", include_str!("home_conflict.rs")),
            ("search.rs", include_str!("search.rs")),
            ("runtime_manager.rs", include_str!("runtime_manager.rs")),
            ("mobile_pairing.rs", include_str!("mobile_pairing.rs")),
        ] {
            for pat in forbidden {
                assert!(
                    !source.contains(pat),
                    "Topbar UI module `{name}` must follow borderless color-block design, found `{pat}`"
                );
            }
        }
    }

    #[test]
    fn topbar_locale_covers_all_ten_shipped_languages() {
        for loc in [
            TopbarLocale::En,
            TopbarLocale::ZhCn,
            TopbarLocale::ZhTw,
            TopbarLocale::Ja,
            TopbarLocale::Ko,
            TopbarLocale::De,
            TopbarLocale::Fr,
            TopbarLocale::Es,
            TopbarLocale::PtBr,
            TopbarLocale::Ru,
        ] {
            assert!(!loc.bcp47().is_empty());
            assert!(!loc.tr("Cancel", "取消", "取消").is_empty());
        }
    }

    #[test]
    fn search_scope_cycles_cleanly() {
        let mut s = GlobalSearchScope::All;
        for _ in 0..5 {
            s = s.next();
        }
        assert_eq!(s, GlobalSearchScope::All);
        assert_eq!(s.prev(), GlobalSearchScope::Actions);
    }

    #[test]
    fn global_search_host_filter_and_session_badge_round_trip() {
        let snap = GlobalSearchSnapshot {
            host_filters: std::sync::Arc::from([
                GlobalSearchHostFilter {
                    id: None,
                    label: "All hosts".to_string(),
                    is_local: false,
                    is_online: true,
                },
                GlobalSearchHostFilter {
                    id: Some("rt-gpu".to_string()),
                    label: "GPU".to_string(),
                    is_local: false,
                    is_online: true,
                },
            ]),
            active_host_filter: Some("rt-gpu".to_string()),
            sections: std::sync::Arc::from([GlobalSearchSection {
                scope: GlobalSearchScope::Sessions,
                heading: "Sessions".to_string(),
                entries: vec![GlobalSearchEntry::Session {
                    section_index: 0,
                    row_index: 0,
                    session_id: "sess-1".to_string(),
                    runtime_id: Some("rt-gpu".to_string()),
                    host_badge: Some("GPU".to_string()),
                    agent_id: "codex".to_string(),
                    agent_label: "Codex".to_string(),
                    title: "Train model".to_string(),
                    title_highlights: Vec::new(),
                    project_name: Some("ml".to_string()),
                    excerpt: None,
                    excerpt_highlights: Vec::new(),
                    relative_time: "2m".to_string(),
                }],
            }]),
            ..GlobalSearchSnapshot::default()
        };
        let snap = std::sync::Arc::new(snap);
        let (bridge, _rx) = GlobalSearchBridge::new(std::sync::Arc::clone(&snap));
        let latest = bridge.latest_snapshot();
        assert!(std::sync::Arc::ptr_eq(&latest, &snap));
        assert_eq!(latest, snap);
    }

    #[test]
    fn paired_device_kind_classification_distinguishes_phones_from_desktop_and_tui() {
        assert_eq!(
            PairedDeviceKind::classify("PJD110", false),
            PairedDeviceKind::Phone
        );
        assert_eq!(
            PairedDeviceKind::classify("PCAM00", false),
            PairedDeviceKind::Phone
        );
        assert_eq!(
            PairedDeviceKind::classify("Pixel 9 Pro", false),
            PairedDeviceKind::Phone
        );
        assert_eq!(
            PairedDeviceKind::classify("iPhone 16", false),
            PairedDeviceKind::Phone
        );
        assert_eq!(
            PairedDeviceKind::classify("Vibex Desktop", false),
            PairedDeviceKind::Desktop
        );
        assert_eq!(
            PairedDeviceKind::classify("MacBook Pro", false),
            PairedDeviceKind::Desktop
        );
        assert_eq!(
            PairedDeviceKind::classify("Work PC", false),
            PairedDeviceKind::Desktop
        );
        assert_eq!(
            PairedDeviceKind::classify("公司桌面端", false),
            PairedDeviceKind::Desktop
        );
        assert_eq!(
            PairedDeviceKind::classify("Vibex TUI", false),
            PairedDeviceKind::Terminal
        );
        assert_eq!(
            PairedDeviceKind::classify("Linux TUI", false),
            PairedDeviceKind::Terminal
        );
        assert_eq!(
            PairedDeviceKind::classify("Vibex CLI", false),
            PairedDeviceKind::Terminal
        );
        // Live vscreen capability identifies a phone even if renamed to a desktop-like name.
        assert_eq!(
            PairedDeviceKind::classify("Vibex Desktop", true),
            PairedDeviceKind::Phone
        );
    }
}
