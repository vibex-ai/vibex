//! Platform-neutral locale classification shared by the native clients.
//!
//! The clients deliberately support only the languages for which Vibex ships
//! complete product copy.  Any other system language falls back to English.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Locale {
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

impl Locale {
    /// Select product copy without introducing a client-global locale dependency.
    /// `en` in this locale.
    ///
    /// The two Chinese arguments stay in the signature because every call site
    /// spells its sentence in all three shipped languages. The seven languages
    /// added later are keyed by the English sentence in
    /// [`crate::locale_copy`], so no call site has to name them.
    pub fn text(self, en: &'static str, zh_cn: &'static str, zh_tw: &'static str) -> &'static str {
        match self {
            Self::En => en,
            Self::ZhCn => zh_cn,
            Self::ZhTw => zh_tw,
            other => crate::locale_copy::localized(other, en),
        }
    }

    /// Selects `en`/`zh_cn`/`zh_tw` (or the shared catalogue row for other
    /// locales) and replaces `{name}` placeholders from `args`.
    pub fn text_filled(
        self,
        en: &'static str,
        zh_cn: &'static str,
        zh_tw: &'static str,
        args: &[(&str, String)],
    ) -> String {
        let mut value = self.text(en, zh_cn, zh_tw).to_string();
        for (name, replacement) in args {
            value = value.replace(&format!("{{{name}}}"), replacement);
        }
        value
    }

    /// `en` in this locale, or English when the copy table has no row for it.
    pub fn localized(self, en: &'static str) -> &'static str {
        match self {
            Self::En | Self::ZhCn | Self::ZhTw => en,
            other => crate::locale_copy::localized(other, en),
        }
    }

    pub const fn tag(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::PtBr => "pt-BR",
            Self::Ru => "ru",
        }
    }

    /// The three slots a new-session sentence is drawn from, in the order the
    /// reader's language puts them: the words before the Agent's mark, the
    /// connector, and the words after it.
    ///
    /// English keeps the phrase whole and ends on the mark — a sentence as
    /// ordinary as "start something new" has no room for a conjunction on its
    /// left. Chinese reads the connector first, which is what lands the mark
    /// between it and the words it governs. Every native client splits the
    /// sentence here, so the Agent's mark falls in the same place in all of
    /// them rather than each client deciding again what its language means.
    pub fn new_session_slogan(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::En => ("Start something new", "with", ""),
            Self::ZhCn => ("", "和", "开始新的工作"),
            Self::ZhTw => ("", "和", "開始新的工作"),
            Self::Ja => ("", "と ", "新しい作業を始める"),
            Self::Ko => ("", "와 함께 ", "새로운 작업 시작"),
            Self::De => ("Etwas Neues starten", "mit", ""),
            Self::Fr => ("Commencer quelque chose de nouveau", "avec", ""),
            Self::Es => ("Empieza algo nuevo", "con", ""),
            Self::PtBr => ("Comece algo novo", "com", ""),
            Self::Ru => ("Начните новое", "с", ""),
        }
    }

    /// The new-session sentence with the Agent's name where its mark stands.
    ///
    /// The mark is the one part of the line a screen reader cannot read, so the
    /// sentence is spoken with the name in its place. A page with no Agent
    /// chosen yet has nothing to put there and says the plain sentence instead.
    pub fn new_session_slogan_spoken(self, agent: Option<&str>) -> String {
        let (lead, connector, trail) = self.new_session_slogan();
        let agent = agent.map(str::trim).filter(|agent| !agent.is_empty());
        match agent {
            Some(agent) => [lead, connector, agent, trail]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
            None => [lead, connector, trail]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    /// Resolve a BCP-47 or POSIX-style locale identifier.
    ///
    /// Chinese script/region variants are kept distinct; all non-Chinese
    /// languages intentionally use the English product copy.
    pub fn from_system_tag(tag: Option<&str>) -> Self {
        let tag = tag
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .replace('_', "-");
        if tag.starts_with("zh-tw")
            || tag.starts_with("zh-hk")
            || tag.starts_with("zh-mo")
            || tag == "yue"
            || tag.starts_with("yue-")
            || tag.split('-').any(|part| part == "hant")
        {
            Self::ZhTw
        } else if tag == "zh" || tag.starts_with("zh-") || tag == "cmn" || tag.starts_with("cmn-") {
            Self::ZhCn
        } else if tag.starts_with("ja") {
            Self::Ja
        } else if tag.starts_with("ko") {
            Self::Ko
        } else if tag.starts_with("de") {
            Self::De
        } else if tag.starts_with("fr") {
            Self::Fr
        } else if tag.starts_with("es") {
            Self::Es
        } else if tag.starts_with("pt") {
            // Brazilian Portuguese is the only Portuguese Vibex ships; a
            // European tag resolves here too rather than falling back to
            // English, which would be a language the reader did not pick.
            Self::PtBr
        } else if tag.starts_with("ru") {
            Self::Ru
        } else {
            Self::En
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Locale;

    #[test]
    fn resolves_supported_and_unknown_system_languages() {
        assert_eq!(Locale::from_system_tag(Some("zh_CN.UTF-8")), Locale::ZhCn);
        assert_eq!(Locale::from_system_tag(Some("zh-Hans-CN")), Locale::ZhCn);
        assert_eq!(Locale::from_system_tag(Some("zh-TW")), Locale::ZhTw);
        assert_eq!(Locale::from_system_tag(Some("zh-Hant")), Locale::ZhTw);
        assert_eq!(Locale::from_system_tag(Some("zh-HK")), Locale::ZhTw);
        assert_eq!(Locale::from_system_tag(Some("yue-Hant-HK")), Locale::ZhTw);
        assert_eq!(Locale::from_system_tag(Some("cmn-Hans-CN")), Locale::ZhCn);
        assert_eq!(Locale::from_system_tag(Some("en-US")), Locale::En);
        assert_eq!(Locale::from_system_tag(None), Locale::En);
        // A language no client ships still falls back to English.
        assert_eq!(Locale::from_system_tag(Some("th-TH")), Locale::En);
        assert_eq!(Locale::from_system_tag(Some("xx-YY")), Locale::En);
    }

    /// Every language the clients ship resolves from its own tag, including the
    /// POSIX uppercase form a Linux `LANG` uses.
    #[test]
    fn resolves_every_shipped_language() {
        for (tag, expected) in [
            ("en-US", Locale::En),
            ("zh-CN", Locale::ZhCn),
            ("zh-TW", Locale::ZhTw),
            ("ja", Locale::Ja),
            ("ja_JP.UTF-8", Locale::Ja),
            ("ko-KR", Locale::Ko),
            ("de", Locale::De),
            ("de_DE.UTF-8", Locale::De),
            ("fr-FR", Locale::Fr),
            ("es-ES", Locale::Es),
            ("pt-BR", Locale::PtBr),
            ("pt_PT.UTF-8", Locale::PtBr),
            ("ru-RU", Locale::Ru),
        ] {
            assert_eq!(Locale::from_system_tag(Some(tag)), expected, "{tag}");
        }
    }

    /// The added languages translate through the shared catalogue, and a string
    /// the catalogue does not carry stays English rather than going blank.
    #[test]
    fn the_added_languages_read_the_catalogue_and_fall_back_to_english() {
        assert_eq!(Locale::Ja.text("Settings", "设置", "設定"), "設定");
        assert_eq!(Locale::De.text("Cancel", "取消", "取消"), "Abbrechen");
        assert_eq!(
            Locale::Ru.text("Retry", "重试", "重試"),
            "Повторить попытку"
        );
        // The three shipped languages keep their own arguments.
        assert_eq!(Locale::ZhCn.text("Settings", "设置", "設定"), "设置");
        assert_eq!(Locale::En.text("Settings", "设置", "設定"), "Settings");
        // A sentence with no row is shown in English, not dropped.
        let missing = "a sentence the catalogue has never seen";
        assert_eq!(Locale::Ja.text(missing, "", ""), missing);
    }

    /// The sentence is split by the client's language only, so the shared
    /// splitter is what puts the Agent's mark in the same place in every
    /// client. Chinese reads its connector first and English reads its phrase
    /// whole, and the spoken form is the sentence with the mark's Agent named.
    #[test]
    fn the_new_session_sentence_is_split_and_spoken_the_same_way() {
        assert_eq!(
            Locale::En.new_session_slogan(),
            ("Start something new", "with", "")
        );
        assert_eq!(
            Locale::ZhCn.new_session_slogan(),
            ("", "和", "开始新的工作")
        );
        assert_eq!(
            Locale::ZhTw.new_session_slogan(),
            ("", "和", "開始新的工作")
        );

        assert_eq!(
            Locale::En.new_session_slogan_spoken(Some("Codex")),
            "Start something new with Codex"
        );
        assert_eq!(
            Locale::ZhCn.new_session_slogan_spoken(Some("Codex")),
            "和 Codex 开始新的工作"
        );
        // A page with no Agent chosen yet says the sentence alone rather than
        // leaving a hole where the mark would stand.
        assert_eq!(
            Locale::ZhCn.new_session_slogan_spoken(None),
            "和 开始新的工作"
        );
        assert_eq!(
            Locale::En.new_session_slogan_spoken(Some("   ")),
            "Start something new with"
        );
    }

    #[test]
    fn copy_rows_are_sorted_and_cover_phone_operator_and_im_surfaces() {
        let rows = crate::locale_copy::COPY_ROWS;
        for pair in rows.windows(2) {
            assert!(
                pair[0].en < pair[1].en,
                "COPY_ROWS must stay strictly sorted for binary search: {:?} >= {:?}",
                pair[0].en,
                pair[1].en
            );
        }

        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        for key in [
            "TOOLS & CONTROL",
            "CONNECTIONS",
            "Phone control",
            "Live preview",
            "Relay live preview",
            "Preview size",
            "Any route",
            "Direct only",
            "Bandwidth",
            "Stills only",
            "Waiting for the first frame…",
            "{frames} frames",
            "last {age}",
            "External control",
            "Access tokens",
            "Create token",
            "Permissions and limits",
            "Recent activity",
            "IM channels",
            "IM channels (beta)",
            "Add a Telegram bot",
            "Paired identities",
            "Session bindings",
            "Default session for /new",
            "Reply language",
            "Connected to {bot} in {title}.",
            "Connected to {bot}.",
            "Device",
            "Isolated Android virtual screen (main screen untouched)",
            "Launch {app} on {device}?",
        ] {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for {key:?}"));
            for locale in added_locales {
                assert_ne!(
                    row.get(locale),
                    key,
                    "{key:?} must be translated for {locale:?}"
                );
            }
        }
    }

    #[test]
    fn compute_worker_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let compute_keys = [
            "Paired workers, agent access, jobs and wipe receipts",
            "Compute workers",
            "Packing",
            "Awaiting approval",
            "Uploading",
            "Wiping",
            "Timed out",
            "Lost",
            "Update needed",
            "Ready for jobs",
            "Not taking jobs",
            "{running} running · {queued} queued",
            "This worker only reports status. Update vibex-server on it to run jobs.",
            "Windows workers cannot run jobs yet; run the worker under WSL2, Linux or macOS.",
            "A job directory could not be verified as deleted; restart the worker after checking it.",
            "Wiped {files} files, {dirs} folders, {links} links · {bytes}",
            "Wipe verified",
            "Wipe not verified",
            "Manifest {hash}",
            "Exit {code}",
            "Duration {duration}",
            "Output {size}",
            "Waiting for the worker",
            "Compute workers are managed by the runtime they are paired with. Switch to the local runtime to see them.",
            "Valid for 10 minutes",
            "Run on the worker machine:",
            "Turn on Tailscale or Direct access in Remote access first, then run on the worker: vibex-server worker pair --runtime <URL> --code {code}",
            "No compute worker is paired yet. Add one, then run the pairing command on the worker machine.",
            "Allow agents to run jobs",
            "Jobs run as the worker's OS user and can read anything that user can, including the worker's pairing secrets. Run each worker as a dedicated OS user, and use separate users for runtimes that do not trust each other.",
            "Add compute worker",
            "Paired workers",
            "Agents can use a worker only after you allow it. Every run still asks for approval.",
            "No compute jobs yet.",
            "Cancel job",
            "Jobs",
            "Compute workers could not be read.",
            "The compute worker could not be updated.",
            "The job could not be cancelled.",
            "The pairing code could not be created.",
        ];
        // Labels the page shares with other surfaces already have rows (some
        // legitimately read the same in a language, such as "Offline").
        for key in [
            "Loading",
            "Refresh",
            "Pairing code",
            "Copy command",
            "Queued",
            "Preparing",
            "Running",
            "Failed",
            "Cancelled",
            "Denied",
            "Error",
            "Revoked",
            "Offline",
            "Command copied",
            "Succeeded",
        ] {
            assert!(
                crate::locale_copy::row_for(key).is_some(),
                "missing locale_copy row for shared key {key:?}"
            );
        }
        for key in compute_keys {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for compute key {key:?}"));
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                // Placeholders survive translation.
                for placeholder in [
                    "{running}",
                    "{queued}",
                    "{files}",
                    "{bytes}",
                    "{hash}",
                    "{code}",
                    "{size}",
                    "{duration}",
                ] {
                    assert_eq!(
                        key.contains(placeholder),
                        translated.contains(placeholder),
                        "{key:?} keeps {placeholder} in {locale:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn bot_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let bot_keys = [
            "New Bot",
            "Create Bot",
            "Pause All",
            "All paused",
            "Needs you",
            "Needs you · {count}",
            "Today (24h)",
            "Today (24h) · {delivered} delivered · {blockers} blockers",
            "Working · {count} worker",
            "Working · {count} workers",
            "Start fresh",
            "Quota paused · Auto-resume scheduled",
            "Quota paused · Resumes at {time}",
            "Authorize access to {project}",
            "Connect {channel}",
            "Create specialist Bot: {name}",
            "Active workers",
            "Open items",
            "Memory & routine",
            "MEMORY.md budget",
            "Cross-session DREAM",
            "Scan DREAM",
            "Overnight memory tidy-up",
            "SOUL.md changed on disk",
            "Accept disk",
            "Restore DB",
            "Multi-Bot rooms",
            "Create Room",
            "IM channel commands",
            "Authority host",
            "Always-on Home",
            "Local Home",
            "Portable Bot bundle",
            "Export Bot",
            "Engineering Partner",
            "PR Reviewer",
            "Repo Health Watcher",
            "Bug Detective",
            "Release Assistant",
            "Custom Bot",
            "Warm & detailed",
            "Structured bullets",
            "Standard engineering (worktree edits + ask on push)",
            "High autonomy (worktree + tests + draft PR)",
            "Manager + Worktree Workers",
            "Direct in Workspace",
            "In 3 hours",
            "Today 18:00",
            "Tomorrow 09:00",
            "Next Monday 09:00",
            "Snooze · {label}",
            "Bot activity",
            "All quiet. No Bots need a decision right now.",
            "SOUL.md changed on disk — review on Desktop.",
            "[Bots · {count} needs you]",
            "[Bot Rooms · {count}]",
            " Needs you ({count}) ",
            "Keys: j/k move  a approve  d dismiss  o open  Esc close",
        ];

        for key in bot_keys {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for Bot key {key:?}"));
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
            }
        }

        // Verify Locale::text_filled across all 10 shipped languages.
        for locale in [
            Locale::En,
            Locale::ZhCn,
            Locale::ZhTw,
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ] {
            let rendered = locale.text_filled(
                "Needs you · {count}",
                "待你处理 · {count}",
                "待你處理 · {count}",
                &[("count", "3".to_string())],
            );
            assert!(
                rendered.contains('3') && !rendered.contains("{count}"),
                "placeholder not substituted for {locale:?}: {rendered:?}"
            );
        }
    }

    #[test]
    fn helper_ai_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let helper_ai_keys = [
            "Helper AI",
            "One model configuration shared by small built-in AI helpers.",
            "Helper AI source",
            "Where small built-in AI helpers send their one-shot requests: the Model Gateway or a saved Provider.",
            "Test the Helper AI",
            "Send a short test request with the current Helper AI settings.",
            "Off",
            "Model Gateway",
            "Provider",
            "Source",
            "Where helper requests go. The Model Gateway applies your routes, limits and usage statistics, where helper calls appear as \"helper\"; a Provider is called directly.",
            "Choose a model",
            "Gateway model",
            "A model one of your enabled route groups serves.",
            "The Model Gateway is not running. Turn it on in the Config Center, or choose a Provider instead.",
            "The Model Gateway serves no models yet. Create a route group in the Config Center first.",
            "Choose a Provider",
            "A saved Provider, called directly with its own Key.",
            "Model",
            "One of the Provider's enabled models.",
            "The Provider chosen for the Helper AI was deleted or disabled. Choose a Provider again, or enable it in the Config Center.",
            "No Provider is configured yet. Add one in the Config Center first.",
            "Run options",
            "Temperature",
            "Lower is steadier; higher is more varied.",
            "Max output tokens",
            "The longest reply a helper may ask for.",
            "Timeout",
            "How long one helper request may take before it is abandoned.",
            "Shorter timeout",
            "Longer timeout",
            "Include project context",
            "Let helpers that support it also send the project's CLAUDE.md and AGENTS.md.",
            "Check",
            "Test",
            "Sends \"Reply with OK\" with the settings above.",
            "Connected:",
            "Privacy: drafts are sent to the selected provider. Helper requests carry only the text a helper works on, and nothing is sent while the source is Off.",
            "Choose a source and a model first.",
            "The runtime has no active backend.",
        ];

        for key in helper_ai_keys {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for Helper AI key {key:?}"));
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                if !(key == "Source" && locale == Locale::Fr) {
                    assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                }
            }
        }
    }

    #[test]
    fn commit_message_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let commit_message_keys = [
            "Writing message…",
            "Cancel generating the commit message",
            "Generate commit message",
            "Open Helper AI settings",
            "You edited the message while it was being written, so it was left as is. Suggested message:",
            "Turn on the Helper AI in Settings → Helper AI to generate commit messages.",
            "Choose a model for the Helper AI in Settings → Helper AI.",
            "The Helper AI runs only on a local runtime, so commit messages can't be generated for this remote workspace.",
            "Select the changes to commit first.",
            "The Helper AI isn't fully set up. Check its model or Provider in Settings → Helper AI.",
            "The Model Gateway isn't running. Start it, or choose a Provider in Settings → Helper AI.",
            "The Helper AI took too long to answer. Try again, or allow more time in Settings → Helper AI.",
            "The model couldn't be reached or refused the request. Try again later.",
            "The model answered with an empty message. Try again.",
            "The Helper AI runs only on a local runtime.",
            "Couldn't generate a commit message. Try again.",
        ];

        for key in commit_message_keys {
            let row = crate::locale_copy::row_for(key).unwrap_or_else(|| {
                panic!("missing locale_copy row for commit-message key {key:?}")
            });
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
            }
        }
    }

    #[test]
    fn relay_refusal_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let keys = [
            "Blocked by the Relay",
            "Could not connect to the Relay. Check your network or proxy settings and try again",
            "Could not reach the Relay. Check your network or proxy settings and try again",
            "Daily limit reached",
            "The Relay connection timed out. Check your network or proxy settings and try again",
            "The Relay has temporarily blocked this network. Vibex will retry automatically",
            "The Relay has temporarily blocked this network. Try again later.",
            "The Relay refused the connection at one of its limits",
            "The Relay refused the connection at one of its limits. Try again later.",
            "The Relay's daily traffic allowance is used up. Try again after 00:00 UTC.",
            "The Relay's daily traffic allowance is used up. Vibex will reconnect after it resets at 00:00 UTC",
        ];

        for key in keys {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for Relay key {key:?}"));
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                assert!(
                    !translated.to_lowercase().contains("self-hosted"),
                    "{key:?} must not call the Relay self-hosted for {locale:?}"
                );
                if key.contains("00:00 UTC") {
                    assert!(
                        translated.contains("00:00"),
                        "{key:?} must keep the reset time for {locale:?}: {translated:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn ad_hoc_split_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let keys = [
            "A session in this split already belongs to a session group.",
            "Close pane",
            "Close split pane",
            "New chat here",
            "Open in split",
            "Remove from split",
            "Save as group",
            "Save as group needs at least two sessions in the split.",
            "Save as group needs every pane in one Worktree.",
            "This split already has the most panes it can hold ({limit}).",
        ];

        for key in keys {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for ad-hoc split key {key:?}"));
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                if key.contains("{limit}") {
                    assert!(
                        translated.contains("{limit}"),
                        "{key:?} must preserve {{limit}} placeholder for {locale:?}: {translated:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn project_port_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let keys = [
            "The machine this import came from is no longer paired.",
            "Source machine",
            "This window has no local runtime to import into.",
            "No other machine is paired yet. Pair one in Remote access first.",
            "Unfinished imports",
            "{project} from {machine}",
            "{machine} runs an older Vibex that cannot send projects. Update it to import its projects.",
            "No projects to import on this machine.",
            "Include agent sessions",
            "Files to copy",
            "{count} files · {size}",
            "Stashes",
            "Agent sessions",
            "Excluded files",
            "{count} possible secrets will be copied. Check these files before you continue:",
            "Enter an absolute folder path.",
            "This folder already exists and is not empty. Choose another folder.",
            "Target folder on this machine",
            "Restoring files and Git history…",
            "Importing sessions {done} of {total}",
            "Downloading {done} of {total}",
            "Paused. You can resume later, even after restarting Vibex.",
            "Closing this dialog pauses the import.",
            "This import is still restoring files in the background. Try again in a moment.",
            "Project imported to {path}",
            "{count} sessions imported",
            "{count} sessions could not be imported",
            "Some restored files differ from the source. Review the project before you use it.",
            "Symlinks skipped: {count}",
            "Start Import",
            "Connecting to {machine}…",
            "Packing the project on {machine}…",
            "Import Project from Another Machine",
            "Import Project from Another Machine…",
            "Import to This Machine",
            "Import to This Machine…",
        ];
        let placeholders = [
            "{count}",
            "{size}",
            "{done}",
            "{total}",
            "{path}",
            "{machine}",
            "{project}",
        ];

        for key in keys {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for project port key {key:?}"));
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                for placeholder in placeholders {
                    if key.contains(placeholder) {
                        assert!(
                            translated.contains(placeholder),
                            "{key:?} must preserve {placeholder} for {locale:?}: {translated:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn composer_rephrase_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let keys = [
            "Rephrase draft with Helper AI",
            "Choose a Helper AI model in Settings → Helper AI first.",
            "The Model Gateway isn't running. Start it, or point the Helper AI at a Provider.",
            "The Helper AI took too long to answer. Try again.",
            "The model refused the request or couldn't be reached.",
            "The model returned an empty answer. Try again.",
            "Fix spelling",
            "Rephrase",
            "Improve with context",
            "Optional: how to rewrite it (e.g. more concise)",
            "Rephrasing runs on a local runtime only.",
            "The rewrite dropped or changed a mention or attachment, so it wasn't applied. Try again.",
            "This draft has mentions or attachments and also contains ⟦ ⟧ brackets, which the rephraser reserves for them.",
            "The draft changed while the rewrite was running. Run it again.",
            "There's no text to rewrite, only mentions and attachments.",
            "Rephrasing failed: {message}",
            "Rephrase prompt with Helper AI",
            "Sends CLAUDE.md and AGENTS.md from this workspace as reference (up to 8 KB each). They are never added to your message.",
            "The Helper AI is off. Choose where helper requests go in Settings → Helper AI.",
            "Open Helper AI settings",
            "Rephrasing…",
            "No changes suggested.",
            "Try again",
            "Rephrase prompt",
            "Draft rephrased",
        ];

        for key in keys {
            let row = crate::locale_copy::row_for(key).unwrap_or_else(|| {
                panic!("missing locale_copy row for composer rephrase key {key:?}")
            });
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                if key.contains("{message}") {
                    assert!(
                        translated.contains("{message}"),
                        "{key:?} must preserve {{message}} placeholder for {locale:?}: {translated:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn paired_phone_settings_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let keys = [
            "Allow Agents to control paired phones on an isolated virtual screen.",
            "No paired phones yet. Connect a phone to enable phone control.",
            "Paired mobile devices and per-device phone control switches",
            "Paired phones",
            "Paired phones are managed by the local runtime. Switch to the local runtime to view them and change phone control access.",
            "Paired phones could not be read.",
            "Phone control access could not be updated.",
        ];
        for key in [
            "Connect a device",
            "Connected now",
            "Loading",
            "Online",
            "Phone control",
            "Refresh",
        ] {
            assert!(
                crate::locale_copy::row_for(key).is_some(),
                "missing locale_copy row for shared paired phone key {key:?}"
            );
        }
        for key in keys {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for paired phone key {key:?}"));
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
            }
        }
    }

    #[test]
    fn bot_and_repo_hub_settings_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let keys = [
            "Bot inspector width",
            "Bot workspace",
            "Choose the default tab when opening Repo Hub",
            "Choose which view opens first when entering Repo Hub from the sidebar.",
            "Composer PR / Issue references",
            "Control Repo Hub visibility in the sidebar and its default landing view.",
            "Default Repo Hub tab",
            "Default width of the Bot inspector drawer",
            "Default width of the right-hand Bot inspector drawer (20 px steps).",
            "Display Git worktrees created by Bots inside the Projects sidebar.",
            "Display Repo Hub in the left sidebar top navigation. Re-enable here after hiding it from the context menu.",
            "Enable Bot",
            "Enable or disable Bot workspace mode and sidebar switcher",
            "Enable the Bots sidebar mode switcher, Bot workbench, and session handoff to Bots.",
            "Fetch and display the active branch's pull-request status inside the Git panel.",
            "Git branch PR status card",
            "No custom Bot pins, groups, tags, or inspector width overrides.",
            "Reset Bot sidebar organization",
            "Show @pr, @issue, and @ci suggestions in the chat composer",
            "Show @pr, @issue, @ci, and # quick-reference suggestions above the chat composer.",
            "Show Bot unread badge",
            "Show Bot-created worktrees",
            "Show Git worktrees created by Bots in the Projects sidebar",
            "Show Repo Hub in sidebar",
            "Show active branch pull-request status in the Git panel",
            "Show or hide Repo Hub in the left sidebar top navigation",
            "Show unread message counts on the Bots sidebar tab",
            "Show unread message counts on the Bots tab in the sidebar switcher.",
            "Sidebar & layout",
            "Sidebar & navigation",
            "Turn the Bot workspace entry on or off. You can re-enable it here anytime.",
            "Workbench integrations",
            "{pins} pinned item(s), {groups} custom group(s). Reset to clear pins, groups, tags, and custom drawer width.",
        ];
        for key in [
            "Automation",
            "Bot",
            "CI Runs",
            "Issues",
            "Projects",
            "Pull Requests",
            "Releases",
            "Repo Hub",
            "Reset",
        ] {
            assert!(
                crate::locale_copy::row_for(key).is_some(),
                "missing locale_copy row for shared Bot/Repo Hub key {key:?}"
            );
        }
        for key in keys {
            let row = crate::locale_copy::row_for(key).unwrap_or_else(|| {
                panic!("missing locale_copy row for Bot/Repo Hub settings key {key:?}")
            });
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                for placeholder in ["{pins}", "{groups}"] {
                    if key.contains(placeholder) {
                        assert!(
                            translated.contains(placeholder),
                            "{key:?} must preserve {placeholder} for {locale:?}: {translated:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn copy_rows_cover_plugins_marketplace_surface() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let shared_brand_or_cognate_keys = [
            "Plugins",
            "Marketplace",
            "Public",
            "Versions",
            "Destination host",
        ];
        for key in shared_brand_or_cognate_keys {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for plugin key {key:?}"));
            for locale in added_locales {
                assert!(
                    !row.get(locale).trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
            }
        }

        let translated_keys = [
            "Import plugin",
            "Create with AI",
            "Create plugin with AI",
            "Official & Verified",
            "Community",
            "Native UI",
            "MCP Bundles",
            "Bot Extensions",
            "Development",
            "Productivity",
            "Try theme",
            "Apply theme",
            "Install & apply",
            "Install plugin",
            "Uninstall plugin",
            "Check updates",
            "Review plugin update",
            "Approve & update",
            "Auto-update",
            "Manual only",
            "Pin version",
            "Resume updates",
            "Connect GitHub",
            "Publish plugin",
            "Publish to GitHub",
            "Upload private plugin",
            "Validate package",
            "Runtime diagnostics",
            "HostChannel RPC calls",
            "Permissions",
            "No special permissions required",
            "Open external link",
            "A plugin asked to open an external link. Verify the destination host before continuing.",
            "Discover themes, native UI panels, and MCP/Skill bundles or create your own",
            "Installing \"{name}\"...",
            "Previewing \"{name}\"",
            "Uninstall \"{name}\"? Projected MCP servers, Skills, Prompts, and theme registrations from this plugin will be removed.",
            "{enabled} active of {total} installed · themes, native UI & tool bundles",
            "{count} plugin update(s) available",
            "{count} UI views",
            "{count} themes",
            "{count} MCP servers",
            "{count} Skills",
            "{count} Prompts",
            "{count} Agent tools",
            "OS Keychain ({hint})",
            "{active} (total {total})",
            "{allowed} allowed / {denied} denied",
            "{reloads} reloads / {errors} errors",
            "Views: {views} · Themes: {themes} · MCP: {mcp} · Skills: {skills} · Permissions: {perms}",
            "Published v{version} · {url} (SHA-256: {sha})",
            "Updated {name} to v{version}",
            "Switched {name} to v{version} (pinned)",
            "Updated visibility for `{slug}` to {visibility}",
            "Created `{name}` in {dir} and attached in local dev mode with live hot reload.",
        ];
        let placeholders = [
            "{name}",
            "{enabled}",
            "{total}",
            "{count}",
            "{hint}",
            "{active}",
            "{allowed}",
            "{denied}",
            "{reloads}",
            "{errors}",
            "{views}",
            "{themes}",
            "{mcp}",
            "{skills}",
            "{perms}",
            "{version}",
            "{url}",
            "{sha}",
            "{slug}",
            "{visibility}",
            "{dir}",
        ];
        for key in translated_keys {
            let row = crate::locale_copy::row_for(key)
                .unwrap_or_else(|| panic!("missing locale_copy row for plugin key {key:?}"));
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                for placeholder in placeholders {
                    if key.contains(placeholder) {
                        assert!(
                            translated.contains(placeholder),
                            "{key:?} must preserve {placeholder} for {locale:?}: {translated:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn universal_file_workbench_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        // Core UI keys across DataTable, Archive, Media, Hex, LogStream, Mobile PDF,
        // Diagrams, Multi-Encoding, Modern Images, and Bot Live Stage Document.
        let required_keys = [
            "7z archive",
            "Apache Parquet columnar file",
            "Archive contents",
            "Archive unavailable",
            "Binary data",
            "Binary file",
            "Binary hex preview",
            "Browse entries",
            "Buffering",
            "Byte Inspector",
            "CSV export is available on Desktop",
            "Cnt {count}",
            "Comma (,)",
            "Compressed",
            "Compression",
            "Copied diagram SVG",
            "Copy SVG",
            "Delimiter",
            "Delimiter: Comma (,)",
            "Delimiter: Pipe (|)",
            "Delimiter: Semicolon (;)",
            "Delimiter: Tab (\\t)",
            "Diagram",
            "Dispatch to chat",
            "Dispatched notes to chat",
            "Document",
            "ELF 32-bit executable / shared object",
            "ELF 64-bit executable / shared object",
            "ELF binary",
            "Edit cell",
            "Edit diagram source",
            "Empty binary file (0 B)",
            "Empty file",
            "Encoding",
            "Enter a hex (0x1A0) or decimal offset",
            "Enter a read-only SELECT query above and press Run SQL",
            "Entries",
            "Entry preview unavailable",
            "Export CSV",
            "Export SVG",
            "Exported CSV",
            "Exported diagram PNG",
            "Exported diagram SVG",
            "Extract",
            "Extract file",
            "Extract to workspace",
            "Extracted {files} files ({size}) to {dir}",
            "Extracting",
            "FLAC lossless audio",
            "Failed to decode binary slice: {error}",
            "Failed to export CSV: {error}",
            "Failed to export SVG: {error}",
            "Failed to write PNG: {error}",
            "Filter entries",
            "Filter rows",
            "Filter stream lines (case-insensitive)",
            "First row is data",
            "First row is header",
            "Format",
            "GZIP compressed stream",
            "Head",
            "Hex inspection task stopped unexpectedly",
            "ISO BMFF / MP4 container",
            "Image payload empty",
            "Inspecting archive",
            "JPEG image",
            "JVM Class bytecode",
            "Key",
            "Line #",
            "Loading PDF",
            "Loading rows",
            "Loading structured data",
            "Log stream task stopped unexpectedly",
            "Mach-O binary",
            "Mono",
            "Native media codec unavailable",
            "No matching entries",
            "No matching lines in scanned range",
            "Note at current time",
            "Notes",
            "Nullable",
            "OFFSET",
            "Offset",
            "Ogg container",
            "Open document",
            "Open in Hex",
            "Open in system app",
            "Open structured table view",
            "PDF document",
            "PNG image",
            "Pin note",
            "Pin notes along the timeline and dispatch them to chat",
            "Pipe (|)",
            "Playing",
            "Preparing media stream",
            "Preview diagram",
            "Preview unavailable",
            "Quote slice to AI",
            "Quoted log lines to chat",
            "Quoted slice to chat",
            "Read-only",
            "Reading binary slice",
            "Reading entry",
            "Rendering page",
            "Reopen with encoding",
            "Reset zoom to 100% (Cmd/Ctrl+0)",
            "Row groups",
            "Rows",
            "Run SQL",
            "SELECT * FROM table LIMIT 100",
            "SQL queries are available for SQLite databases",
            "SQLite 3 database",
            "STREAM",
            "Save or discard unsaved changes before reopening with another encoding",
            "Save or discard unsaved changes before switching to Table view",
            "Save with encoding",
            "Schema",
            "Schema definition",
            "Select a workspace before inspecting binary files",
            "Select a workspace before streaming log files",
            "Select any file in the archive tree to inspect its contents without extracting",
            "Semicolon (;)",
            "Showing first 256 KB of this entry; extract to workspace to inspect the full file",
            "Size",
            "Stereo",
            "Streaming bounded log window",
            "Switch to Split or Source view to inspect and edit the diagram syntax.",
            "System image codec unavailable",
            "Tab (\\t)",
            "Table",
            "Tables & Views",
            "Tail",
            "Timestamp marker",
            "Timestamp notes",
            "Unable to open data file",
            "Unable to play media on this host",
            "Unable to preview PDF",
            "Unable to render diagram preview",
            "Uncompressed",
            "Updating page",
            "Viewport load failed: {error}",
            "WAV audio",
            "WebAssembly binary (WASM)",
            "Windows PE / DOS executable",
            "XZ compressed stream",
            "ZIP container",
            "Zoom in (Ctrl/Cmd + Wheel)",
            "Zoom out (Ctrl/Cmd + Wheel)",
            "Zstandard compressed stream",
            "[line truncated at 8 KiB]",
            "non-UTF-8",
            "{count} ch",
            "{rows} rows · {ms} ms",
            "Σ {sum} · Avg {avg} · Cnt {count}",
        ];
        // Words or code snippets that legitimately stay identical in some Latin-script languages.
        let allowed_cognates = [
            "Compression",
            "Document",
            "Format",
            "Mono",
            "Notes",
            "Nullable",
            "OFFSET",
            "Offset",
            "Pipe (|)",
            "SELECT * FROM table LIMIT 100",
            "STREAM",
            "Schema",
            "Stereo",
            "Tab (\\t)",
            "{count} ch",
        ];
        let placeholders = [
            "{files}", "{size}", "{dir}", "{error}", "{count}", "{rows}", "{ms}", "{sum}", "{avg}",
        ];

        for key in required_keys {
            let row = crate::locale_copy::row_for(key).unwrap_or_else(|| {
                panic!("missing locale_copy row for file workbench key {key:?}")
            });
            let allow_same = allowed_cognates.contains(&key);
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert!(
                    !translated.ends_with("...") && !translated.ends_with('…'),
                    "{key:?} must not end with ellipsis for {locale:?}: {translated:?}"
                );
                if !allow_same {
                    assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                }
                for placeholder in placeholders {
                    if key.contains(placeholder) {
                        assert!(
                            translated.contains(placeholder),
                            "{key:?} must preserve {placeholder} for {locale:?}: {translated:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn office_workbench_copy_rows_cover_all_shipped_languages() {
        let added_locales = [
            Locale::Ja,
            Locale::Ko,
            Locale::De,
            Locale::Fr,
            Locale::Es,
            Locale::PtBr,
            Locale::Ru,
        ];
        let required_keys = [
            "Reading flow",
            "A4 pages",
            "Slide wall",
            "Exit show",
            "Review stream",
            "Send notes to chat ({n})",
            "AI rewrite",
            "AI polish",
            "AI formula",
            "AI assistant",
            "Stage proposal",
            "Keep tracked",
            "New from template",
            "Save macro-free copy",
            "Read-only · Macro isolated",
            "Fonts ({n})",
            "Export slide PNG",
            "Insert picture from workspace",
            "Insert native PowerPoint table",
            "Slide layout",
            "Hide slide",
            "Show slide",
            "Table cell R{r}C{c}",
            "Row {row} · {pt} pt",
            "Column {col}",
            "Conditional ▾",
            "Dropdown list validation",
            "Text to columns",
            "Insert inline image from workspace",
            "Header, Footer & Page Numbers",
            "Insert Footnote / Endnote",
            "Office background task stopped unexpectedly",
            "Office Git diff task stopped unexpectedly",
            "Please address these anchored review notes as lossless Office edit proposals:",
            "Please record the following requested change as an advisory review note without altering protected OOXML structures ({code}): {message}",
        ];
        let placeholders = [
            "{n}",
            "{r}",
            "{c}",
            "{row}",
            "{pt}",
            "{col}",
            "{code}",
            "{message}",
        ];

        for key in required_keys {
            let row = crate::locale_copy::row_for(key).unwrap_or_else(|| {
                panic!("missing locale_copy row for Office workbench key {key:?}")
            });
            for locale in added_locales {
                let translated = row.get(locale);
                assert!(
                    !translated.trim().is_empty(),
                    "{key:?} must not be empty for {locale:?}"
                );
                assert!(
                    !translated.ends_with("...") && !translated.ends_with('…'),
                    "{key:?} must not end with ellipsis for {locale:?}: {translated:?}"
                );
                assert_ne!(translated, key, "{key:?} must be translated for {locale:?}");
                for placeholder in placeholders {
                    if key.contains(placeholder) {
                        assert!(
                            translated.contains(placeholder),
                            "{key:?} must preserve {placeholder} for {locale:?}: {translated:?}"
                        );
                    }
                }
            }
        }
    }
}
