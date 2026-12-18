//! Shared 10-language locale helper for Vibex Native Shell (`nsh`) surfaces.

/// Locale mirrored from the host application across all 10 shipped languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NshLocale {
    #[default]
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
    De,
    Fr,
    Es,
    PtBr,
    Ru,
}

impl NshLocale {
    pub const ALL: [Self; 10] = [
        Self::En,
        Self::ZhCn,
        Self::ZhTw,
        Self::Ja,
        Self::Ko,
        Self::De,
        Self::Fr,
        Self::Es,
        Self::PtBr,
        Self::Ru,
    ];

    pub const fn from_shared(locale: vibex_ui::locale::Locale) -> Self {
        match locale {
            vibex_ui::locale::Locale::En => Self::En,
            vibex_ui::locale::Locale::ZhCn => Self::ZhCn,
            vibex_ui::locale::Locale::ZhTw => Self::ZhTw,
            vibex_ui::locale::Locale::Ja => Self::Ja,
            vibex_ui::locale::Locale::Ko => Self::Ko,
            vibex_ui::locale::Locale::De => Self::De,
            vibex_ui::locale::Locale::Fr => Self::Fr,
            vibex_ui::locale::Locale::Es => Self::Es,
            vibex_ui::locale::Locale::PtBr => Self::PtBr,
            vibex_ui::locale::Locale::Ru => Self::Ru,
        }
    }

    pub const fn shared(self) -> vibex_ui::locale::Locale {
        match self {
            Self::En => vibex_ui::locale::Locale::En,
            Self::ZhCn => vibex_ui::locale::Locale::ZhCn,
            Self::ZhTw => vibex_ui::locale::Locale::ZhTw,
            Self::Ja => vibex_ui::locale::Locale::Ja,
            Self::Ko => vibex_ui::locale::Locale::Ko,
            Self::De => vibex_ui::locale::Locale::De,
            Self::Fr => vibex_ui::locale::Locale::Fr,
            Self::Es => vibex_ui::locale::Locale::Es,
            Self::PtBr => vibex_ui::locale::Locale::PtBr,
            Self::Ru => vibex_ui::locale::Locale::Ru,
        }
    }

    /// Translate product copy for the active locale, delegating non-EN/ZH
    /// languages through the shared `vibex-ui` locale table.
    pub fn tr(self, en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
        let translated = self.shared().text(en, zh_cn, zh_tw);
        if translated.is_empty() {
            en
        } else {
            translated
        }
    }

    /// Format a translated template by replacing `{key}` placeholders.
    pub fn tr_fmt(
        self,
        en: &'static str,
        zh_cn: &'static str,
        zh_tw: &'static str,
        args: &[(&str, String)],
    ) -> String {
        let mut rendered = self.tr(en, zh_cn, zh_tw).to_string();
        for (key, value) in args {
            rendered = rendered.replace(&format!("{{{key}}}"), value);
        }
        rendered
    }

    /// Canonical BCP-47 language tag.
    pub const fn bcp47(self) -> &'static str {
        match self {
            Self::En => "en-US",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::Ja => "ja-JP",
            Self::Ko => "ko-KR",
            Self::De => "de-DE",
            Self::Fr => "fr-FR",
            Self::Es => "es-ES",
            Self::PtBr => "pt-BR",
            Self::Ru => "ru-RU",
        }
    }

    /// Convert to `nsh_core::platform::Locale` for `AppView::set_locale`.
    pub fn to_nsh_locale(self) -> Option<nsh_core::platform::Locale> {
        nsh_core::platform::Locale::parse(self.bcp47())
    }
}
