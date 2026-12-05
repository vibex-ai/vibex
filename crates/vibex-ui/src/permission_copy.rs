//! Shared localization for runtime-authored permission request cards.
//!
//! The desktop runtime records canonical English titles and detail rows in
//! SQLite so every surface (desktop, mobile, terminal) can render the same
//! permission card in its own active language — including historical cards
//! after a user changes languages.

use crate::locale::Locale;
use crate::locale_copy;

/// Canonical detail value emitted by the phone runtime for virtual-screen app launches.
const PHONE_VIRTUAL_SCREEN_DETAIL: &str = "Isolated Android virtual screen (main screen untouched)";

/// Localizes a known runtime-generated permission card title.
///
/// Returns `None` when `title` is not a recognized runtime template so callers
/// can apply their own generic fallbacks or display the original text verbatim.
pub fn localize_permission_title(locale: Locale, title: &str) -> Option<String> {
    let trimmed = title.trim();
    if let Some(body) = trimmed
        .strip_prefix("Launch ")
        .and_then(|rest| rest.strip_suffix('?'))
        && let Some((app, device)) = body.rsplit_once(" on ")
    {
        let app = app.trim();
        let device = device.trim();
        if !app.is_empty() && !device.is_empty() {
            return Some(match locale {
                Locale::En => format!("Launch {app} on {device}?"),
                Locale::ZhCn => format!("要在 {device} 上启动 {app} 吗？"),
                Locale::ZhTw => format!("要在 {device} 上啟動 {app} 嗎？"),
                other => locale_copy::fill(
                    other,
                    "Launch {app} on {device}?",
                    &[("app", app.to_string()), ("device", device.to_string())],
                ),
            });
        }
    }
    None
}

/// Normalizes a permission detail label to lowercase ASCII alphanumerics for matching.
pub fn normalize_permission_detail_label(label: &str) -> String {
    label
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Localizes a permission card detail label when it matches a known runtime key.
pub fn localize_permission_detail_label(locale: Locale, label: &str) -> String {
    match normalize_permission_detail_label(label).as_str() {
        "cwd" | "workdir" | "workingdirectory" => locale
            .text("Working directory", "工作目录", "工作目錄")
            .to_string(),
        "args" | "arguments" => locale.text("Arguments", "参数", "參數").to_string(),
        normalized if normalized.contains("env") => locale
            .text("Environment", "环境变量", "環境變數")
            .to_string(),
        "device" => locale.text("Device", "设备", "裝置").to_string(),
        "package" => locale.text("Package", "包名", "套件名稱").to_string(),
        "display" => locale.text("Display", "屏幕", "螢幕").to_string(),
        "agent" => locale.text("Agent", "Agent", "Agent").to_string(),
        _ => label.to_string(),
    }
}

/// Localizes a permission card detail value when it matches a known runtime phrase.
pub fn localize_permission_detail_value(locale: Locale, value: &str) -> String {
    match value.trim() {
        PHONE_VIRTUAL_SCREEN_DETAIL => locale
            .text(
                PHONE_VIRTUAL_SCREEN_DETAIL,
                "独立 Android 虚拟副屏（不影响主屏幕）",
                "獨立 Android 虛擬副螢幕（不影響主螢幕）",
            )
            .to_string(),
        _ => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_launch_title_localizes_across_shipped_languages() {
        let raw = "Launch com.sankuai.meituan on PJD110?";
        assert_eq!(
            localize_permission_title(Locale::En, raw).as_deref(),
            Some("Launch com.sankuai.meituan on PJD110?")
        );
        assert_eq!(
            localize_permission_title(Locale::ZhCn, raw).as_deref(),
            Some("要在 PJD110 上启动 com.sankuai.meituan 吗？")
        );
        assert_eq!(
            localize_permission_title(Locale::ZhTw, raw).as_deref(),
            Some("要在 PJD110 上啟動 com.sankuai.meituan 嗎？")
        );
        assert_eq!(
            localize_permission_title(Locale::Ja, raw).as_deref(),
            Some("PJD110 で com.sankuai.meituan を起動しますか？")
        );
        assert_eq!(
            localize_permission_title(Locale::ZhCn, "Run npm test"),
            None
        );
    }

    #[test]
    fn phone_detail_labels_and_values_localize_without_altering_unknown_entries() {
        assert_eq!(
            localize_permission_detail_label(Locale::ZhCn, "Device"),
            "设备"
        );
        assert_eq!(
            localize_permission_detail_label(Locale::ZhTw, "Device"),
            "裝置"
        );
        assert_eq!(
            localize_permission_detail_label(Locale::Ja, "Device"),
            "デバイス"
        );

        assert_eq!(
            localize_permission_detail_label(Locale::ZhCn, "Package"),
            "包名"
        );
        assert_eq!(
            localize_permission_detail_label(Locale::ZhTw, "Package"),
            "套件名稱"
        );

        assert_eq!(
            localize_permission_detail_label(Locale::ZhCn, "Display"),
            "屏幕"
        );
        assert_eq!(
            localize_permission_detail_label(Locale::ZhTw, "Display"),
            "螢幕"
        );

        assert_eq!(
            localize_permission_detail_label(Locale::ZhCn, "Agent"),
            "Agent"
        );
        assert_eq!(
            localize_permission_detail_label(Locale::Ja, "Agent"),
            "エージェント"
        );

        assert_eq!(
            localize_permission_detail_value(Locale::ZhCn, PHONE_VIRTUAL_SCREEN_DETAIL),
            "独立 Android 虚拟副屏（不影响主屏幕）"
        );
        assert_eq!(
            localize_permission_detail_value(Locale::ZhTw, PHONE_VIRTUAL_SCREEN_DETAIL),
            "獨立 Android 虛擬副螢幕（不影響主螢幕）"
        );
        assert_eq!(
            localize_permission_detail_value(Locale::Ja, PHONE_VIRTUAL_SCREEN_DETAIL),
            "独立した Android 仮想スクリーン（メイン画面には影響しません）"
        );

        assert_eq!(
            localize_permission_detail_label(Locale::ZhCn, "Custom"),
            "Custom"
        );
        assert_eq!(
            localize_permission_detail_value(Locale::ZhCn, "PJD110"),
            "PJD110"
        );
    }
}
