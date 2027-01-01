use super::*;

/// Changing the provider moves the chip's Agent with the configuration.
///
/// A provider choice can name a different Agent, and the chip has to follow
/// both halves: leaving the old Agent id in the mention kept the trigger on
/// the new configuration while the chip still addressed the old
/// collaborator, so the message went to one Agent and the controls showed
/// another.
#[test]
fn a_chip_follows_the_agent_a_new_provider_names() {
    let claude = AgentId::parse("claude").unwrap();
    let codex = AgentId::parse("codex").unwrap();

    // The chip as it stands: Claude, with an unset depth.
    let before = VibexUseMention::agent(
        &claude,
        &vibex_core::VibexUseRef::runtime_option("option_claude"),
        Some("@Claude"),
    );
    assert_eq!(before.agent_id.as_ref(), Some(&claude));

    // The reader picks a Codex entry with a depth.
    let mut chosen = SessionRuntimeSelection::provider(
        codex.clone(),
        ProviderProfileId::parse("provider_local").unwrap(),
        "gpt-5",
    );
    chosen.reasoning_effort = Some("high".to_string());
    let reference = vibex_core::VibexUseRef::runtime_option(
        &vibex_desktop_runtime::selection_fingerprint(&chosen),
    );

    // What the writer produces: the Agent comes from the choice, not from
    // the chip it replaced.
    let after = VibexUseMention::tuned_agent(
        &chosen.agent_id,
        &reference,
        Some("@Codex"),
        vibex_core::MentionTuning {
            reasoning_effort: chosen.reasoning_effort.clone(),
            ..Default::default()
        },
    );
    assert_eq!(after.agent_id.as_ref(), Some(&codex));
    assert_ne!(after.agent_id, before.agent_id);
    assert_eq!(
        after
            .tuning
            .as_ref()
            .and_then(|t| t.reasoning_effort.as_deref()),
        Some("high"),
        "the tuning travels with the Agent change"
    );
}

/// A chip always resolves to some entry of its Agent, never to nothing.
///
/// Three shapes reach the lookup: the row's own reference, a tuned reference
/// with its tuning beside it, and a tuned reference whose tuning is missing
/// (a draft from before tuning was stored, a token pasted from another
/// window). The first two resolve exactly; the third falls back to the
/// Agent's entry, because blank controls are worse than a conservative
/// answer.
#[test]
fn a_chip_always_resolves_to_one_of_its_agents_entries() {
    let agent_id = AgentId::parse("codex").unwrap();
    let option = SessionRuntimeOption {
        selection: SessionRuntimeSelection::provider(
            agent_id.clone(),
            ProviderProfileId::parse("provider_local").unwrap(),
            "gpt-5",
        ),
        agent_label: "Codex".to_string(),
        auth_source_label: "Local".to_string(),
        model_label: "gpt-5".to_string(),
        reasoning_efforts: vec![SessionConfigValue {
            value: "high".to_string(),
            label: None,
        }],
        modes: Vec::new(),
        features: Vec::new(),
        availability: RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    };
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![option.clone()],
    };

    // 1. The row's own reference: exact match.
    let bare = VibexUseMention::agent(
        &agent_id,
        &vibex_core::VibexUseRef::parse(&runtime_option_ref(&option)).unwrap(),
        Some("@Codex"),
    );
    assert_eq!(
        delegation_chip_selection(&catalog, &bare),
        Some(option.selection.clone())
    );

    // 2. A tuned reference with its tuning: replayed exactly.
    let mut tuned = option.selection.clone();
    tuned.reasoning_effort = Some("high".to_string());
    let tuned_ref = vibex_core::VibexUseRef::runtime_option(
        &vibex_desktop_runtime::selection_fingerprint(&tuned),
    );
    let with_tuning = VibexUseMention::tuned_agent(
        &agent_id,
        &tuned_ref,
        Some("@Codex"),
        vibex_core::MentionTuning {
            reasoning_effort: Some("high".to_string()),
            ..Default::default()
        },
    );
    assert_eq!(
        delegation_chip_selection(&catalog, &with_tuning),
        Some(tuned)
    );

    // 3. The same tuned reference with no tuning beside it: the controls
    // still resolve, to the Agent's entry.
    let without_tuning = VibexUseMention::agent(&agent_id, &tuned_ref, Some("@Codex"));
    assert_eq!(
        delegation_chip_selection(&catalog, &without_tuning),
        Some(option.selection.clone()),
        "a tuned reference without its tuning must not leave the controls blank"
    );

    // 4. A reference to a model this catalogue no longer publishes.
    let mut gone = option.selection.clone();
    gone.model = vibex_core::RuntimeModelSelection::explicit("removed-model");
    let gone_ref = vibex_core::VibexUseRef::runtime_option(
        &vibex_desktop_runtime::selection_fingerprint(&gone),
    );
    let stale = VibexUseMention::agent(&agent_id, &gone_ref, Some("@Codex"));
    assert_eq!(
        delegation_chip_selection(&catalog, &stale),
        Some(option.selection.clone()),
        "a removed model falls back to the Agent instead of going blank"
    );
}

/// The chip lights up exactly when the controls edit it.
///
/// The input's own highlight is a strict range overlap, which leaves both
/// edges dark. A caret resting against the chip is still editing it, so a
/// chip drawn from that rule looked inert while the controls below were
/// pointed at it.
#[test]
fn the_chip_lights_up_exactly_when_the_controls_edit_it() {
    let codex = AgentId::parse("codex").unwrap();
    let mention = VibexUseMention::agent(
        &codex,
        &vibex_core::VibexUseRef::runtime_option("option_codex"),
        Some("@Codex"),
    );
    let content = composer_content_with_mentions("@Codex rest", &[mention]);
    let chip = content.tokens()[0].range();

    for cursor in chip.clone() {
        assert!(
            delegation_chip_is_active(&chip, cursor),
            "a caret at {cursor} inside {chip:?} edits the chip, so it must light up"
        );
        assert!(
            delegation_edit_subject(content.tokens(), cursor).is_some(),
            "the highlight and the subject must agree at {cursor}"
        );
    }
    // The right edge is the caret after the last character: still editing.
    assert!(delegation_chip_is_active(&chip, chip.end));
    assert!(delegation_edit_subject(content.tokens(), chip.end).is_some());

    // One byte past it is the separator, and both must agree it has left.
    assert!(!delegation_chip_is_active(&chip, chip.end + 1));
    assert!(delegation_edit_subject(content.tokens(), chip.end + 1).is_none());
}

/// A new-session draft runs on the chip it names, tuning included.
///
/// The page's own selection describes the Agent being started; the chip
/// describes the collaborator the reader addressed. Reading the page's
/// selection on submit started the session on the wrong configuration while
/// the composer showed the tuned one.
#[test]
fn a_new_session_draft_reads_its_chip_selection() {
    let agent_id = AgentId::parse("codex").unwrap();
    let option = SessionRuntimeOption {
        selection: SessionRuntimeSelection::provider(
            agent_id.clone(),
            ProviderProfileId::parse("provider_local").unwrap(),
            "gpt-5",
        ),
        agent_label: "Codex".to_string(),
        auth_source_label: "Local".to_string(),
        model_label: "gpt-5".to_string(),
        reasoning_efforts: vec![SessionConfigValue {
            value: "high".to_string(),
            label: None,
        }],
        modes: Vec::new(),
        features: Vec::new(),
        availability: RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    };
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![option.clone()],
    };

    // A tuned chip resolves to the tuned selection, which is what the create
    // request now sends.
    let mut tuned = option.selection.clone();
    tuned.reasoning_effort = Some("high".to_string());
    let mention = VibexUseMention::tuned_agent(
        &agent_id,
        &vibex_core::VibexUseRef::runtime_option(&vibex_desktop_runtime::selection_fingerprint(
            &tuned,
        )),
        None,
        vibex_core::MentionTuning {
            reasoning_effort: Some("high".to_string()),
            ..Default::default()
        },
    );
    assert_eq!(
        delegation_chip_selection(&catalog, &mention),
        Some(tuned.clone())
    );
    // The page's own validation accepts it, so the tuned selection is not
    // rejected as "no longer available" on the way out.
    assert!(catalog_has_runtime_selection(&catalog, &tuned));
}

/// The caret decides which chip the controls edit, and moving it away is
/// the way out.
///
/// An earlier version also claimed the only chip in the draft, which made
/// the mode inescapable exactly where it matters most: with one chip no
/// caret position returned the controls to the session, so the reader had
/// to delete the chip to get their own runtime back.
#[test]
fn the_delegation_subject_follows_the_caret() {
    let codex = AgentId::parse("codex").unwrap();
    let claude = AgentId::parse("claude").unwrap();
    let codex_mention = VibexUseMention::agent(
        &codex,
        &vibex_core::VibexUseRef::runtime_option("option_codex"),
        Some("@Codex"),
    );
    let claude_mention = VibexUseMention::agent(
        &claude,
        &vibex_core::VibexUseRef::runtime_option("option_claude"),
        Some("@Claude"),
    );

    // A real draft after picking a chip: the insertion appends one space, so
    // the caret rests one byte past the token.
    let single =
        composer_content_with_mentions("@Codex fix it", std::slice::from_ref(&codex_mention));
    let chip = single.tokens()[0].range();
    assert_eq!(
        delegation_edit_subject(single.tokens(), chip.end).and_then(|m| m.agent_id),
        Some(codex.clone()),
        "a caret inside the chip edits it"
    );
    assert_eq!(
        delegation_edit_subject(single.tokens(), chip.end + 1).and_then(|m| m.agent_id),
        None,
        "one byte past the chip is the separator: the caret has left it"
    );

    // The escape hatch: with one chip, moving the caret away returns the
    // controls to the session. This is the case that used to be a trap —
    // the old rule claimed the only chip from anywhere in the draft, so the
    // mode could not be left without deleting the chip.
    assert_eq!(
        delegation_edit_subject(single.tokens(), 12).and_then(|m| m.agent_id),
        None,
        "a caret away from the only chip must return the session's controls"
    );

    // Two chips: the caret picks one, and between or after them there is
    // none.
    let both =
        composer_content_with_mentions("@Codex @Claude compare", &[codex_mention, claude_mention]);
    let first = both.tokens()[0].range();
    let second = both.tokens()[1].range();
    assert_eq!(
        delegation_edit_subject(both.tokens(), first.start).and_then(|m| m.agent_id),
        Some(codex.clone())
    );
    assert_eq!(
        delegation_edit_subject(both.tokens(), second.start).and_then(|m| m.agent_id),
        Some(claude.clone())
    );
    assert_eq!(
        delegation_edit_subject(both.tokens(), second.end + 1).and_then(|m| m.agent_id),
        None,
        "the separator past the last chip belongs to the sentence"
    );
    assert_eq!(
        delegation_edit_subject(both.tokens(), 20).and_then(|m| m.agent_id),
        None,
        "with the caret away from both, the session owns the controls"
    );
}

/// A tuned chip shows back the exact configuration the reader chose.
///
/// The reference fingerprints a complete selection, so a tuned chip matches
/// no catalogue entry. Its tuning rides in the token id for exactly this
/// reason: falling back to the Agent's first entry would report a provider
/// and model the reader never picked.
#[test]
fn a_tuned_chip_shows_back_the_selection_it_names() {
    let agent_id = AgentId::parse("codex").unwrap();
    let option = SessionRuntimeOption {
        selection: SessionRuntimeSelection::provider(
            agent_id.clone(),
            ProviderProfileId::parse("provider_local").unwrap(),
            "gpt-5",
        ),
        agent_label: "Codex".to_string(),
        auth_source_label: "Local".to_string(),
        model_label: "gpt-5".to_string(),
        reasoning_efforts: vec![
            SessionConfigValue {
                value: "low".to_string(),
                label: None,
            },
            SessionConfigValue {
                value: "high".to_string(),
                label: None,
            },
        ],
        modes: Vec::new(),
        features: Vec::new(),
        availability: RuntimeOptionAvailability::Available,
        member_count: 1,
        auto_routes: false,
    };
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: vec![option.clone()],
    };

    // The bare chip matches its entry exactly.
    let bare = VibexUseMention::agent(
        &agent_id,
        &vibex_core::VibexUseRef::parse(&runtime_option_ref(&option)).unwrap(),
        None,
    );
    assert_eq!(
        delegation_chip_selection(&catalog, &bare),
        Some(option.selection.clone())
    );

    // The tuned chip reports `high`, not the entry's own unset depth.
    let mut tuned = option.selection.clone();
    tuned.reasoning_effort = Some("high".to_string());
    let tuned_mention = VibexUseMention::tuned_agent(
        &agent_id,
        &vibex_core::VibexUseRef::runtime_option(&vibex_desktop_runtime::selection_fingerprint(
            &tuned,
        )),
        None,
        vibex_core::MentionTuning {
            reasoning_effort: Some("high".to_string()),
            ..Default::default()
        },
    );
    assert_eq!(
        delegation_chip_selection(&catalog, &tuned_mention),
        Some(tuned),
        "the controls must show the depth the reader picked"
    );
}

#[test]
fn an_agent_account_is_named_in_the_readers_language() {
    let account = locale::text("Agent account", "Agent 账户", "Agent 帳戶");
    // The runtime's own wording is renamed, and the account hint it keeps
    // behind the name survives.
    assert_eq!(agent_account_display_label("Agent account"), account);
    assert_eq!(
        agent_account_display_label("Default CLI account"),
        account,
        "a label written before the account was renamed still reads as one"
    );
    assert_eq!(
        agent_account_display_label("Agent account - you@example.com"),
        format!("{account} - you@example.com")
    );
    // Names that are not the runtime's wording are left as written.
    assert_eq!(
        agent_account_display_label("Agent account holder"),
        "Agent account holder"
    );
    assert_eq!(agent_account_display_label("Work"), "Work");

    let attribution =
        |auth_source, auth_source_label: &str| vibex_core::TurnExecutionAttributionView {
            agent_label: "Codex".to_string(),
            auth_source_label: auth_source_label.to_string(),
            auth_source,
            model_label: "gpt-5".to_string(),
        };
    let agent_account = attribution(
        Some(vibex_core::RuntimeAuthSource::agent_account(
            vibex_core::AgentAuthContextId::new(),
        )),
        "Agent account - you@example.com",
    );
    assert_eq!(
        runtime_attribution_auth_label(&agent_account),
        format!("{account} - you@example.com")
    );
    let profile = attribution(
        Some(vibex_core::RuntimeAuthSource::provider_profile(
            ProviderProfileId::new(),
        )),
        "Work",
    );
    assert_eq!(runtime_attribution_auth_label(&profile), "Work");
    let unnamed = attribution(None, "Default CLI account - you@example.com");
    assert_eq!(
        runtime_attribution_auth_label(&unnamed),
        format!("{account} - you@example.com"),
        "a record written before the kind travelled with the label still reads as an account"
    );
    let named_by_its_owner = attribution(None, "Work");
    assert_eq!(runtime_attribution_auth_label(&named_by_its_owner), "Work");

    // The composed line a turn without its items left keeps the account's
    // own name too.
    assert_eq!(
        runtime_attribution_line("Codex · Agent account · gpt-5"),
        format!("Codex · {account} · gpt-5")
    );
    assert_eq!(
        runtime_attribution_line("Codex · Work · gpt-5"),
        "Codex · Work · gpt-5"
    );
}

#[test]
fn the_readiness_model_keeps_the_reasons_apart() {
    // A remote seat can be told apart before anything else is considered:
    // no button here can install a driver on another machine.
    assert_eq!(
        computer_readiness(false, &DriverState::Missing, None, false),
        ComputerReadiness::RemoteRuntime
    );
    // Nothing found.
    assert_eq!(
        computer_readiness(true, &DriverState::Unknown, None, false),
        ComputerReadiness::DriverMissing
    );
    // Found but silent: its own state, and Install is still the fix.
    let silent = DriverState::Installed {
        path: std::path::PathBuf::from("/usr/bin/cua-driver"),
        version: None,
        responsive: false,
    };
    let readiness = computer_readiness(true, &silent, None, false);
    assert!(
        matches!(readiness, ComputerReadiness::DriverUnresponsive { .. }),
        "{readiness:?}"
    );
    assert!(readiness.installs_driver());
    // A driver the runtime refuses: the sentence must not send the reader
    // back to Install, and the button must not invite a second install.
    for reason in [
        ComputerUnavailableReason::NoDesktopSession,
        ComputerUnavailableReason::RunningAsRoot,
        ComputerUnavailableReason::PlatformUnsupported,
        ComputerUnavailableReason::EngineMissing,
    ] {
        let readiness = computer_readiness(
            true,
            &installed_driver(),
            Some(&availability_with(Some(reason))),
            true,
        );
        assert!(
            matches!(readiness, ComputerReadiness::Blocked { .. }),
            "{reason:?} produced {readiness:?}"
        );
        assert!(
            !readiness.installs_driver(),
            "{reason:?} is not an install problem"
        );
        assert!(readiness.driver_present());
    }
    // A permission is the one blocked-looking state that a person clears.
    let readiness = computer_readiness(
        true,
        &installed_driver(),
        Some(&availability_with(Some(
            ComputerUnavailableReason::PermissionRestartRequired,
        ))),
        true,
    );
    assert!(matches!(
        readiness,
        ComputerReadiness::PermissionPending {
            restart_required: true,
            ..
        }
    ));
    // Ready, and the switch simply off.
    assert!(matches!(
        computer_readiness(
            true,
            &installed_driver(),
            Some(&availability_with(None)),
            true
        ),
        ComputerReadiness::Ready { .. }
    ));
    assert!(matches!(
        computer_readiness(
            true,
            &installed_driver(),
            Some(&availability_with(Some(
                ComputerUnavailableReason::FeatureDisabled
            ))),
            false
        ),
        ComputerReadiness::Off { .. }
    ));
}

#[test]
fn the_readiness_note_never_claims_a_missing_driver_that_is_present() {
    let mut status = ComputerSettingsStatus {
        driver: DriverState::Missing,
        ..ComputerSettingsStatus::default()
    };
    let note = computer_readiness_note(&ComputerReadiness::DriverMissing, &status);
    assert!(note.contains("No driver"), "{note}");
    // Never probed is its own sentence: "no driver" would be a claim the
    // page cannot make before a check.
    let unchecked = ComputerSettingsStatus::default();
    let note = computer_readiness_note(&ComputerReadiness::DriverMissing, &unchecked);
    assert!(note.contains("Not checked"), "{note}");
    status.driver = installed_driver();
    // The bug this test exists for: a driver that is there, with the
    // runtime refusing for another reason, must not be reported as absent
    // while the Install button is disabled.
    let blocked = computer_readiness(
        true,
        &status.driver,
        Some(&availability_with(Some(
            ComputerUnavailableReason::RunningAsRoot,
        ))),
        true,
    );
    let note = computer_readiness_note(&blocked, &status);
    assert!(note.contains("/usr/bin/cua-driver"), "{note}");
    assert!(note.contains("root"), "{note}");
    assert!(!note.contains("No driver"), "{note}");
    // A silent file says so, and names the path it found.
    let silent = DriverState::Installed {
        path: std::path::PathBuf::from("/opt/stale/cua-driver"),
        version: None,
        responsive: false,
    };
    let note = computer_readiness_note(
        &computer_readiness(true, &silent, None, false),
        &ComputerSettingsStatus {
            driver: silent,
            ..ComputerSettingsStatus::default()
        },
    );
    assert!(note.contains("/opt/stale/cua-driver"), "{note}");
    assert!(!note.contains("No driver"), "{note}");

    // When an installed driver has a newer upstream release, the readiness
    // note surfaces the latest version inline.
    let ready = computer_readiness(
        true,
        &installed_driver(),
        Some(&availability_with(None)),
        true,
    );
    let outdated_note = computer_readiness_note(
        &ready,
        &ComputerSettingsStatus {
            driver: installed_driver(),
            driver_update: Some(vibex_computer::driver::DriverUpdateInfo {
                current_version: Some("0.31.0".to_string()),
                latest_version: Some("0.82.1".to_string()),
                update_available: true,
                release_notes_url: None,
            }),
            ..ComputerSettingsStatus::default()
        },
    );
    assert!(outdated_note.contains("0.82.1"), "{outdated_note}");
}

/// The master switch is disabled exactly while an install is the action
/// that changes the state: no driver, a file that does not answer, or a
/// failed install. Every other state keeps the switch live, because a flip
/// there reaches a named outcome — a permission prompt, a refusal, another
/// machine's own runtime — rather than a promise nothing can keep.
#[test]
fn the_master_switch_is_gated_only_while_an_install_is_the_missing_action() {
    let silent = DriverState::Installed {
        path: std::path::PathBuf::from("/opt/stale/cua-driver"),
        version: None,
        responsive: false,
    };
    for (readiness, gated) in [
        // Never probed, not found, found but silent, installing, or failed.
        (
            computer_readiness(true, &DriverState::Unknown, None, false),
            true,
        ),
        (
            computer_readiness(true, &DriverState::Missing, None, false),
            true,
        ),
        (computer_readiness(true, &silent, None, false), true),
        (
            computer_readiness(true, &DriverState::Installing, None, false),
            true,
        ),
        (
            computer_readiness(
                true,
                &DriverState::InstallFailed {
                    detail: "the installer exited 1".to_string(),
                },
                None,
                false,
            ),
            true,
        ),
        // A driver that answered: the switch belongs to the reader, whether
        // the feature is off, on, or waiting on the operating system.
        (
            computer_readiness(true, &installed_driver(), None, false),
            false,
        ),
        (
            computer_readiness(
                true,
                &installed_driver(),
                Some(&availability_with(Some(
                    ComputerUnavailableReason::PermissionRestartRequired,
                ))),
                true,
            ),
            false,
        ),
        (
            computer_readiness(
                true,
                &installed_driver(),
                Some(&availability_with(Some(
                    ComputerUnavailableReason::NoDesktopSession,
                ))),
                true,
            ),
            false,
        ),
        // A paired runtime on another machine owns the desktop and its
        // driver; this window has nothing local to demand first.
        (
            computer_readiness(false, &DriverState::Missing, None, false),
            false,
        ),
    ] {
        assert_eq!(readiness.installs_driver(), gated, "{readiness:?}");
    }
}

#[test]
fn the_capability_rows_report_what_this_platform_cannot_do() {
    // Wayland without the opt-in cannot drive an occluded surface. The row
    // stays supported because a foreground takeover is still possible — the
    // honest answer is "it asks first", not "impossible" — while a platform
    // with neither says so.
    let wayland = ComputerAvailability {
        platform: ComputerPlatform::LinuxWayland,
        support: ComputerPlatformSupport::for_platform(ComputerPlatform::LinuxWayland, false),
        ..ComputerAvailability::unavailable(ComputerUnavailableReason::FeatureDisabled, None)
    };
    let rows = computer_capability_rows(Some(&wayland));
    let focus = rows
        .iter()
        .find(|row| row.label == "Acting without taking focus")
        .expect("the focus row exists");
    assert!(focus.supported);
    let no_input = ComputerAvailability {
        platform: ComputerPlatform::Unknown,
        support: ComputerPlatformSupport::for_platform(ComputerPlatform::Unknown, false),
        ..ComputerAvailability::unavailable(ComputerUnavailableReason::PlatformUnsupported, None)
    };
    let rows = computer_capability_rows(Some(&no_input));
    assert!(
        rows.iter().any(|row| !row.supported),
        "a platform that cannot capture or inject must say so"
    );
    // X11 claims every row it is offered.
    let x11 = ComputerAvailability {
        platform: ComputerPlatform::LinuxX11,
        support: ComputerPlatformSupport::for_platform(ComputerPlatform::LinuxX11, false),
        ..ComputerAvailability::unavailable(ComputerUnavailableReason::FeatureDisabled, None)
    };
    assert!(
        computer_capability_rows(Some(&x11))
            .iter()
            .all(|row| row.supported)
    );
    // Without a probe nothing is claimed as unsupported.
    assert!(
        computer_capability_rows(None)
            .iter()
            .all(|row| row.supported)
    );
}

#[test]
fn the_permission_summary_names_all_three_states() {
    let report = ComputerPermissionReport {
        accessibility: ComputerPermissionState::Granted,
        screen_recording: ComputerPermissionState::RestartRequired,
        input_injection: ComputerPermissionState::NotRequired,
        restart_required_after_grant: true,
    };
    let availability = ComputerAvailability {
        permissions: report,
        ..ComputerAvailability::unavailable(ComputerUnavailableReason::PermissionPending, None)
    };
    let summary = computer_permission_summary(Some(&availability), true);
    assert!(summary.contains("granted"));
    assert!(summary.contains("restart needed"));
    assert!(summary.contains("not required"));
    // Nothing is probed while the switch is off, and the page says that
    // rather than reporting three permissions that were never read.
    assert!(
        computer_permission_summary(Some(&availability), false).contains("once computer use is on")
    );
    assert!(computer_permission_summary(None, true).contains("Not checked"));
    // A platform that gates none of the three says it once.
    let free = ComputerAvailability {
        permissions: ComputerPermissionReport::unsupported(),
        ..ComputerAvailability::unavailable(ComputerUnavailableReason::FeatureDisabled, None)
    };
    assert!(computer_permission_summary(Some(&free), true).contains("does not gate"));
}

#[test]
fn worktree_assistance_context_is_bounded_structured_and_keeps_finalization_with_the_user() {
    let source_workspace_id = WorkspaceId::new();
    let target_workspace_id = WorkspaceId::new();
    let operation = GitWorktreeOperationRecord {
        operation_id: RequestId::new(),
        project_id: ProjectId::new(),
        source_workspace_id: Some(source_workspace_id),
        target_workspace_id: Some(target_workspace_id),
        operation: GitWorktreeOperationKind::MergeBack,
        status: GitWorktreeOperationStatus::NeedsResolution,
        worktree_path: None,
        branch: Some("feature/lifecycle".into()),
        base_ref: Some("main".into()),
        head_before: Some("a".repeat(40)),
        head_after: None,
        error: None,
        detail: GitWorktreeOperationDetail {
            target_branch: Some("main".into()),
            expected_source_head: Some("b".repeat(40)),
            expected_target_head: Some("a".repeat(40)),
            merge_strategy: Some(GitWorktreeMergeStrategy::NoFfMerge),
            conflicts: vec![GitWorktreeConflictFile {
                path: "src/lib.rs".into(),
                kind: GitWorktreeConflictKind::BothModified,
                binary: false,
                resolved: false,
            }],
            ..GitWorktreeOperationDetail::default()
        },
        created_at_ms: 1,
        updated_at_ms: 1,
    };

    let prompt = worktree_assistance_prompt(&operation);
    assert!(prompt.len() <= 64 * 1024);
    assert!(prompt.contains("feature/lifecycle"));
    assert!(prompt.contains("src/lib.rs [both_modified]"));
    assert!(prompt.contains(&"b".repeat(40)));
    assert!(prompt.contains("Do not run git merge --continue"));
    assert!(prompt.contains("The user owns staging review and final continue/abort"));
}

#[test]
fn worktree_assistance_uses_its_own_task_and_the_typed_session_binding() {
    let source = crate::app::app_source();
    let assistance = source
        .split_once("    pub(crate) fn assist_worktree_merge(")
        .and_then(|(_, tail)| tail.split_once("\n    fn activate_and_toggle_project("))
        .map(|(body, _)| body)
        .unwrap();
    assert!(assistance.contains("worktree_assistance_task"));
    assert!(assistance.contains("git_worktree_bind_assistance_session"));
    assert!(assistance.contains("worktree-assistance-context:"));
    assert!(!assistance.contains("self.agent_action_pending = true"));
}

#[test]
fn disabled_layout_memory_clears_only_remembered_layout_state() {
    let mut state = DesktopUiStateV1::default();
    state.workbench.remember_layout = false;
    state.workbench.selected_file_path = Some("src/app.rs".into());
    state.workbench.preview_visible = true;
    state.preview.layout.tabs.insert(
        "file:src/app.rs".into(),
        vibex_desktop_model::PreviewTab {
            id: "file:src/app.rs".into(),
            target: vibex_desktop_model::PreviewTarget::File {
                path: "src/app.rs".into(),
            },
            created_at_ms: 1,
            pinned: true,
            temporary: false,
        },
    );
    state.composer.terminal_ids.push("terminal-1".into());
    state.workbench.default_new_session_location = NewSessionLocation::NewWorktree;
    state.appearance.reduced_motion = true;
    state.terminal_preferences.shell = Some("/bin/zsh".into());

    apply_layout_memory_preference(&mut state);

    assert!(!state.workbench.remember_layout);
    assert_eq!(state.workbench.selected_file_path, None);
    assert!(!state.workbench.preview_visible);
    assert!(state.preview.layout.tabs.is_empty());
    assert!(state.composer.terminal_ids.is_empty());
    assert_eq!(
        state.workbench.default_new_session_location,
        NewSessionLocation::NewWorktree
    );
    assert!(state.appearance.reduced_motion);
    assert_eq!(
        state.terminal_preferences.shell.as_deref(),
        Some("/bin/zsh")
    );
}

#[test]
fn terminal_preferences_resolve_worktree_project_and_current_file_directories() {
    assert_eq!(
        terminal_preference_target(
            "/repo/worktree",
            Some("/repo"),
            Some("src/app.rs"),
            &TerminalWorkingDirectory::CurrentWorktree,
        ),
        ("/repo/worktree".into(), Some("/repo/worktree".into()))
    );
    assert_eq!(
        terminal_preference_target(
            "/repo",
            Some("/repo"),
            Some("src/app.rs"),
            &TerminalWorkingDirectory::ProjectRoot,
        ),
        ("/repo".into(), Some("/repo".into()))
    );
    assert_eq!(
        terminal_preference_target(
            "/repo/worktree",
            None,
            Some("src/app.rs"),
            &TerminalWorkingDirectory::CurrentFile,
        ),
        ("/repo/worktree".into(), Some("src".into()))
    );
    assert_eq!(
        terminal_preference_target(
            "/repo/worktree",
            None,
            Some("README.md"),
            &TerminalWorkingDirectory::CurrentFile,
        ),
        ("/repo/worktree".into(), Some("/repo/worktree".into()))
    );
}

#[test]
fn completion_notification_requires_an_authoritative_final_message() {
    let session_id = VibexSessionId::new();
    let streaming_item = timeline_item_with_payload(
        &session_id,
        1,
        TimelineSource::Agent,
        TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
            text_delta: "final answer chunk".into(),
            chunk_index: 0,
            phase: Some(AgentMessagePhase::FinalAnswer),
        }),
    );
    let streaming_event = TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: 1,
        item: streaming_item,
    };
    let preferences = DesktopBehaviorUiState::default();
    assert_eq!(
        timeline_notification_kind(&[&streaming_event], &preferences),
        None
    );

    let final_item = indexed_timeline_item(&session_id, 2, "done");
    let final_event = TimelineLiveEvent {
        session_id,
        sequence: 2,
        item: final_item,
    };
    assert_eq!(
        timeline_notification_kind(&[&final_event], &preferences),
        Some(NotificationKind::Completed)
    );
}

#[test]
fn a_redelivered_timeline_item_does_not_raise_a_second_notification() {
    let session_id = VibexSessionId::new();
    let event = TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: 7,
        item: indexed_timeline_item(&session_id, 7, "done"),
    };
    let first = [event.clone()];
    let (fresh, watermark) = new_timeline_notification_events(&first, None);
    assert_eq!(fresh.len(), 1);
    assert_eq!(watermark, Some(7));

    // The polling fallback redelivers the same committed item. It is not
    // past the watermark, so it cannot raise the completion a second time.
    let replay = [event];
    let (fresh, watermark) = new_timeline_notification_events(&replay, watermark);
    assert!(fresh.is_empty());
    assert_eq!(watermark, Some(7));

    // A genuinely newer item still gets through.
    let newer = TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: 8,
        item: indexed_timeline_item(&session_id, 8, "again"),
    };
    let later = [newer];
    let (fresh, watermark) = new_timeline_notification_events(&later, watermark);
    assert_eq!(fresh.len(), 1);
    assert_eq!(watermark, Some(8));
}

#[test]
fn timeline_notification_body_uses_the_agent_label() {
    let completed = timeline_notification_body(Some(NotificationKind::Completed), "Codex")
        .expect("completed notification should have a body");
    let needs_input = timeline_notification_body(Some(NotificationKind::NeedsInput), "Claude Code")
        .expect("needs-input notification should have a body");
    let failed = timeline_notification_body(Some(NotificationKind::Failed), "Codex")
        .expect("failed notification should have a body");
    assert!(completed.starts_with("Codex "));
    assert!(needs_input.starts_with("Claude Code "));
    assert!(failed.starts_with("Codex "));
    assert_eq!(timeline_notification_body(None, "Codex"), None);
}

#[test]
fn a_send_failure_only_ended_a_turn_when_the_session_says_so() {
    let session_id = VibexSessionId::new();
    let mut failed = child_agent_session(&session_id, AgentSessionState::Error);
    failed.updated_at_ms = 200;
    let mut idle = failed.clone();
    idle.state = AgentSessionState::Idle;

    assert!(send_failure_ended_a_turn(Some(100), Some(&failed)));
    // A brand-new session has no earlier turn to have left `Error` behind.
    assert!(send_failure_ended_a_turn(None, Some(&failed)));

    // `Error` left over from the last turn, and this send was refused.
    assert!(!send_failure_ended_a_turn(Some(200), Some(&failed)));
    assert!(!send_failure_ended_a_turn(Some(100), Some(&idle)));
    // The snapshot read failed: nothing says the failure was recorded.
    assert!(!send_failure_ended_a_turn(Some(100), None));
}

#[test]
fn remote_turn_timeout_is_harmless_for_running_or_confirmed_turns_only() {
    let session_id = VibexSessionId::new();
    let running = child_agent_session(&session_id, AgentSessionState::Running);
    let initializing = child_agent_session(&session_id, AgentSessionState::Initializing);
    let needs_input = child_agent_session(&session_id, AgentSessionState::NeedsInput);
    let mut idle = child_agent_session(&session_id, AgentSessionState::Idle);
    idle.updated_at_ms = 200;
    let mut failed = child_agent_session(&session_id, AgentSessionState::Error);
    failed.updated_at_ms = 200;

    let submission = |status: MessageSubmissionStatus| MessageSubmissionState {
        submission_id: MessageSubmissionId::new(),
        session_id: session_id.clone(),
        message_idempotency_key: "key-1".to_string(),
        submission_sequence: 1,
        desired_runtime: SessionRuntimeSelection::provider(
            AgentId::parse("codex").unwrap(),
            ProviderProfileId::parse("provider_local").unwrap(),
            "gpt-5",
        ),
        required_switch_id: None,
        status,
        user_message_timeline_item_id: None,
        error_code: None,
        error_detail_redacted: None,
        created_at_ms: 1,
        updated_at_ms: 2,
        dispatched_at_ms: Some(2),
    };

    // Active remote sessions keep running past the 120s RPC deadline.
    assert!(remote_turn_timeout_is_harmless(
        "remote_rpc_timeout",
        Some(&running),
        None
    ));
    assert!(remote_turn_timeout_is_harmless(
        "remote_rpc_timeout",
        Some(&initializing),
        None
    ));
    assert!(remote_turn_timeout_is_harmless(
        "remote_rpc_timeout",
        Some(&needs_input),
        None
    ));

    // Durable submission confirms turns that are still dispatched or completed
    // right around the timeout boundary even if the session is now Idle.
    assert!(remote_turn_timeout_is_harmless(
        "remote_rpc_timeout",
        Some(&idle),
        Some(&submission(MessageSubmissionStatus::Completed))
    ));
    assert!(remote_turn_timeout_is_harmless(
        "remote_rpc_timeout",
        None,
        Some(&submission(MessageSubmissionStatus::Dispatched))
    ));

    // Real failures, non-timeout errors, or unconfirmed idle/missing snapshots
    // must still be surfaced.
    assert!(!remote_turn_timeout_is_harmless(
        "remote_rpc_timeout",
        Some(&failed),
        Some(&submission(MessageSubmissionStatus::Failed))
    ));
    assert!(!remote_turn_timeout_is_harmless(
        "remote_rpc_timeout",
        Some(&idle),
        None
    ));
    assert!(!remote_turn_timeout_is_harmless(
        "remote_rpc_timeout",
        None,
        None
    ));
    assert!(!remote_turn_timeout_is_harmless(
        "remote_disconnected",
        Some(&running),
        Some(&submission(MessageSubmissionStatus::Dispatched))
    ));

    // Continuation RPCs have no submission idempotency key, so a fresh Idle
    // revision after timeout also counts as completed normally.
    assert!(remote_turn_timeout_is_harmless_for_continue(
        "remote_rpc_timeout",
        Some(100),
        Some(&idle)
    ));
    assert!(!remote_turn_timeout_is_harmless_for_continue(
        "remote_rpc_timeout",
        Some(200),
        Some(&idle)
    ));
    assert!(!remote_turn_timeout_is_harmless_for_continue(
        "remote_rpc_timeout",
        Some(100),
        Some(&failed)
    ));

    let mut timeout_banner = Some("remote_rpc_timeout: timed out after 30s".to_string());
    clear_stale_remote_timeout_agent_error(&mut timeout_banner);
    assert_eq!(timeout_banner, None);

    let mut other_banner = Some("provider_error: rate limited".to_string());
    clear_stale_remote_timeout_agent_error(&mut other_banner);
    assert_eq!(
        other_banner.as_deref(),
        Some("provider_error: rate limited")
    );
}

/// A failed send is reported once, on the surface that fits what the runtime
/// recorded about it, and the queued card really reaches the hint layer.
#[gpui::test]
fn a_failed_send_is_reported_once_where_its_account_belongs(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");
    let session_id = VibexSessionId::new();
    let mut failed = child_agent_session(&session_id, AgentSessionState::Error);
    failed.updated_at_ms = 200;

    // Refused before it became a turn: the strip is the only account.
    workbench.update(cx, |this, _| {
        this.report_send_failure(
            &session_id,
            Some(200),
            Some(&failed),
            "refused: reason".into(),
        );
        assert_eq!(this.agent_error.as_deref(), Some("refused: reason"));
        assert!(this.pending_agent_failure_hints.is_empty());
        this.agent_error = None;
    });

    // The user interrupted the turn: the timeline's row is enough.
    workbench.update(cx, |this, _| {
        this.notification_suppressed_session_ids
            .insert(session_id.as_str().to_string());
        this.report_send_failure(&session_id, Some(100), Some(&failed), "code: text".into());
        assert_eq!(this.agent_error, None);
        assert!(this.pending_agent_failure_hints.is_empty());
        this.notification_suppressed_session_ids
            .remove(session_id.as_str());
    });

    // A failed turn joins its card and never also writes the strip.
    workbench.update(cx, |this, cx| {
        this.report_send_failure(&session_id, Some(100), Some(&failed), "code: text".into());
        assert_eq!(this.agent_error, None);
        assert_eq!(this.pending_agent_failure_hints.len(), 1);
        // The hint reaches the layer from the workbench's own render, so the
        // queued failure has to mark it dirty for a retained frame.
        cx.notify();
    });
    settle_hints(cx);
    assert_eq!(mounted_hint_count(cx), 1, "the frame delivers the card");
    workbench.read_with(cx, |this, _| {
        assert!(this.pending_agent_failure_hints.is_empty());
    });
}

/// A mode the authority replaced while committing a runtime selection is
/// reported on the next frame, and the report names the mode the binding
/// actually received.
#[gpui::test]
fn a_normalized_mode_is_reported_on_the_next_frame(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let mut option = new_session_runtime_option("claude", "Claude Code");
    option.modes = vec![
        SessionConfigValue {
            value: "auto".into(),
            label: Some("Auto".into()),
        },
        SessionConfigValue {
            value: "default".into(),
            label: Some("Manual".into()),
        },
    ];
    let mut requested = option.selection.clone();
    requested.mode_id = Some("auto".into());
    let mut persisted = option.selection.clone();
    persisted.mode_id = Some("default".into());

    workbench.update(cx, |this, cx| {
        this.runtime_catalog = Some(Arc::new(SessionRuntimeOptionCatalog {
            revision: 1,
            agents: Vec::new(),
            auth_sources: Vec::new(),
            options: vec![option],
        }));
        this.queue_runtime_mode_notice(&requested, &persisted);
        assert_eq!(this.pending_runtime_mode_notices.len(), 1);
        assert!(
            this.pending_runtime_mode_notices[0].contains("Manual"),
            "the explanation names the mode in use"
        );
        cx.notify();
    });
    settle_hints(cx);
    assert_eq!(
        mounted_hint_count(cx),
        1,
        "the frame delivers the explanation"
    );
    workbench.read_with(cx, |this, _| {
        assert!(this.pending_runtime_mode_notices.is_empty());
    });
}

#[gpui::test]
fn runtime_config_degradation_notice_covers_reasoning_and_deduplicates(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let workbench = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let view =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let mut option = new_session_runtime_option("claude", "Claude Code");
    option.reasoning_efforts = vec![SessionConfigValue {
        value: "high".into(),
        label: Some("High".into()),
    }];
    let mut requested = option.selection.clone();
    requested.reasoning_effort = Some("xhigh".into());
    let mut effective = option.selection.clone();
    effective.reasoning_effort = None;

    workbench.update(cx, |this, _| {
        this.runtime_catalog = Some(Arc::new(SessionRuntimeOptionCatalog {
            revision: 1,
            agents: Vec::new(),
            auth_sources: Vec::new(),
            options: vec![option],
        }));
        this.queue_runtime_config_degradation_notices_once(
            "session:test-1",
            &requested,
            &effective,
        );
        assert_eq!(this.pending_runtime_mode_notices.len(), 1);
        assert!(
            this.pending_runtime_mode_notices[0].contains("xhigh")
                && this.pending_runtime_mode_notices[0].contains("CLI default"),
            "fallback to None should report the CLI default notice: {}",
            this.pending_runtime_mode_notices[0]
        );

        // Re-running with the same scope & degradation must not spam duplicate hints.
        this.queue_runtime_config_degradation_notices_once(
            "session:test-1",
            &requested,
            &effective,
        );
        assert_eq!(this.pending_runtime_mode_notices.len(), 1);
    });
}

/// Every send that runs a turn reports its failure through the one path, so
/// a failed turn cannot come back as a second report beside its card.
#[test]
fn every_turn_running_send_reports_its_failure_through_one_path() {
    let source = crate::app::app_source();
    for send in [
        "dispatch_composer_message_remote",
        "dispatch_admitted_composer_message",
        "continue_session_by_id",
        "replace_latest_user_message",
    ] {
        let body = source
            .split_once(&format!("    fn {send}("))
            .and_then(|(_, tail)| tail.split_once("\n    fn "))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{send} should remain inspectable"));
        assert!(
            body.contains("this.report_send_failure("),
            "{send} should report through report_send_failure"
        );
        assert!(
            !body.contains("Some(format!(\"{}: {}\", error.code, error.message))"),
            "{send} must not write a failed turn to the composer's error strip"
        );
    }
}

#[test]
fn timeline_failure_detail_keeps_each_errors_code_and_text() {
    let session_id = VibexSessionId::new();
    let error = |sequence: i64, code: &str, message: &str| TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence,
        item: timeline_item_with_payload(
            &session_id,
            sequence,
            TimelineSource::Agent,
            TimelinePayload::Error(vibex_core::TimelineErrorPayload {
                code: code.into(),
                message: message.into(),
                recoverable: true,
            }),
        ),
    };
    let capacity = error(1, "codex_error", "Selected model is at capacity.");
    let repeated = error(2, "codex_error", "Selected model is at capacity.");
    let sign_in = error(3, "auth_required", "Sign in first.");
    let done = TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: 4,
        item: indexed_timeline_item(&session_id, 4, "done"),
    };

    assert_eq!(
        timeline_failure_detail(&[&capacity, &done, &repeated, &sign_in]).as_deref(),
        Some("codex_error: Selected model is at capacity.\nauth_required: Sign in first.")
    );
    assert_eq!(timeline_failure_detail(&[&done]), None);
}

#[test]
fn timeline_notification_tone_maps_each_kind() {
    assert!(matches!(
        timeline_notification_tone(NotificationKind::Completed),
        NotificationType::Success
    ));
    assert!(matches!(
        timeline_notification_tone(NotificationKind::NeedsInput),
        NotificationType::Info
    ));
    assert!(matches!(
        timeline_notification_tone(NotificationKind::Failed),
        NotificationType::Error
    ));
}

#[test]
fn shortcut_validation_uses_gpui_native_keystroke_parsing() {
    assert!(shortcut_is_valid(
        "cmd-shift-p",
        gpui::OperatingSystem::Linux
    ));
    assert!(shortcut_is_valid(
        "cmd-shift-t",
        gpui::OperatingSystem::Linux
    ));
    assert!(shortcut_is_valid(
        "ctrl-alt-left",
        gpui::OperatingSystem::Linux
    ));
    assert!(!shortcut_is_valid("", gpui::OperatingSystem::Linux));
    assert!(!shortcut_is_valid(
        "not a shortcut",
        gpui::OperatingSystem::Linux
    ));

    let mut overrides = BTreeMap::new();
    assert_eq!(
        effective_shortcut(&overrides, "open_settings"),
        Some("cmd-,")
    );
    overrides.insert("open_settings".into(), "cmd-shift-,".into());
    assert_eq!(
        effective_shortcut(&overrides, "open_settings"),
        Some("cmd-shift-,")
    );
    assert_eq!(
        effective_shortcut(&overrides, "toggle_composer_mode"),
        Some("cmd-shift-t")
    );
    for keystroke in [
        "cmd-n",
        "cmd-shift-e",
        "cmd-\\",
        "cmd-shift-\\",
        "cmd-alt-right",
        "cmd-alt-left",
    ] {
        assert!(
            shortcut_is_valid(keystroke, gpui::OperatingSystem::Linux),
            "{keystroke} should parse on Linux",
        );
        assert!(
            shortcut_is_valid(keystroke, gpui::OperatingSystem::Mac),
            "{keystroke} should parse on macOS",
        );
    }
    assert_eq!(effective_shortcut(&overrides, "new_session"), Some("cmd-n"));
    assert_eq!(
        effective_shortcut(&overrides, "toggle_preview"),
        Some("cmd-shift-e")
    );
    assert_eq!(
        effective_shortcut(&overrides, "split_session_right"),
        Some("cmd-\\")
    );
    assert_eq!(
        effective_shortcut(&overrides, "split_session_down"),
        Some("cmd-shift-\\")
    );
    assert_eq!(
        effective_shortcut(&overrides, "focus_next_session_pane"),
        Some("cmd-alt-right")
    );
    assert_eq!(
        effective_shortcut(&overrides, "focus_prev_session_pane"),
        Some("cmd-alt-left")
    );
}

#[test]
fn composer_mode_toggle_is_registered_as_a_customizable_action() {
    let source = crate::app::app_source();
    let handler = source
        .split_once("    fn on_toggle_composer_mode(")
        .and_then(|(_, tail)| tail.split_once("\n    fn on_open_settings("))
        .map(|(body, _)| body)
        .expect("composer mode toggle handler should remain inspectable");
    assert!(source.contains("(\"toggle_composer_mode\", \"cmd-shift-t\")"));
    assert!(source.contains("ToggleComposerMode"));
    assert!(source.contains(".on_action(cx.listener(Self::on_toggle_composer_mode))"));
    assert!(source.contains("\"Toggle conversation / terminal\""));
    assert!(source.contains("\"切换对话/终端模式\""));
    assert_eq!(
        settings_section_for_query("输入模式"),
        Some(SettingsSection::Shortcuts)
    );
    assert!(handler.contains("self.composer_terminal_mode = false;"));
    assert!(handler.contains("input.focus(window, cx)"));
    assert!(handler.contains("self.switch_to_composer_terminal("));
}

#[test]
fn timeline_state_does_not_synthesize_a_pending_turn_before_history_is_ready() {
    let session_id = VibexSessionId::parse("session_loading_state").unwrap();

    let loading_state = timeline_session_state_for_render(
        Some(&session_id),
        None,
        true,
        Some(AgentSessionState::Running),
    );
    assert_eq!(loading_state, None);
    assert!(timeline_conversation_turns(&[], loading_state, false).is_empty());

    let mismatched_state = timeline_session_state_for_render(
        Some(&session_id),
        None,
        false,
        Some(AgentSessionState::Running),
    );
    assert_eq!(mismatched_state, None);
    assert!(timeline_conversation_turns(&[], mismatched_state, false).is_empty());

    let render_state = timeline_session_state_for_render(
        Some(&session_id),
        Some(&session_id),
        false,
        Some(AgentSessionState::Running),
    );
    assert_eq!(render_state, Some(AgentSessionState::Running));
    assert_eq!(
        timeline_conversation_turns(&[], render_state, false).len(),
        1
    );
}

#[test]
fn commentary_delta_uses_the_process_streaming_fast_path() {
    let session_id = VibexSessionId::parse("session_commentary_delta").unwrap();
    let item = timeline_item_with_payload(
        &session_id,
        1,
        TimelineSource::Agent,
        TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
            text_delta: "I am checking the final state.".into(),
            chunk_index: 0,
            phase: Some(AgentMessagePhase::Commentary),
        }),
    );
    let event = TimelineLiveEvent {
        session_id,
        sequence: 1,
        item,
    };
    let events = [event];

    assert!(agent_text_append_batch(&events));
    let updates = agent_streaming_delta_updates(&events).unwrap();
    assert_eq!(updates.len(), 1);
    assert!(!updates[0].conclusion);
}

#[test]
fn reasoning_delta_fast_path_matches_full_projection() {
    for mode in [
        ReasoningDisplayMode::Timeline,
        ReasoningDisplayMode::LatestAtBottom,
    ] {
        let session_id = VibexSessionId::parse("session_reasoning_delta").unwrap();
        let mut items = vec![
            timeline_item_with_payload(
                &session_id,
                1,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "question".into(),
                    attachments: Vec::new(),
                    ..Default::default()
                }),
            ),
            timeline_item_with_payload(
                &session_id,
                2,
                TimelineSource::Agent,
                TimelinePayload::Reasoning(ReasoningPayload {
                    text: "  first thought ".into(),
                    is_final: false,
                }),
            ),
        ];
        let mut timeline = TimelineModel::default();
        timeline.replace_authoritative(session_id.clone(), items.clone());
        let mut cache: Rc<Vec<Rc<TimelineConversationTurn>>> = Rc::new(
            timeline_conversation_turns_with_reasoning_mode(
                &timeline.items,
                Some(AgentSessionState::Running),
                true,
                mode,
            )
            .into_iter()
            .map(Rc::new)
            .collect(),
        );
        let render_cache = Rc::new(RefCell::new(cache.clone()));
        let active_turn_ptr = Rc::as_ptr(cache.last().expect("reasoning turn is cached"));

        let next = timeline_item_with_payload(
            &session_id,
            3,
            TimelineSource::Agent,
            TimelinePayload::Reasoning(ReasoningPayload {
                text: "and the next one".into(),
                is_final: false,
            }),
        );
        let events = [TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 3,
            item: next.clone(),
        }];
        assert!(agent_streaming_delta_updates(&events).is_none());
        let updates = agent_reasoning_delta_updates(&events)
            .expect("a trailing thought chunk is an append-only reasoning delta");

        let mut state_cache = None;
        let update =
            with_detached_conversation_turns_render_cache(&mut cache, &render_cache, |cache| {
                append_agent_reasoning_deltas_to_cache(
                    cache,
                    &mut state_cache,
                    mode,
                    Some(2),
                    &updates,
                )
            })
            .expect("the streaming reasoning tail can be extended in place");
        assert_eq!(
            active_turn_ptr,
            Rc::as_ptr(cache.last().expect("appended turn stays cached")),
            "streaming append must reuse the active turn allocation"
        );
        assert!(Rc::ptr_eq(
            render_cache
                .borrow()
                .last()
                .expect("render cache stays synchronized"),
            cache.last().expect("appended turn stays cached")
        ));

        items.push(next);
        let expected: Vec<Rc<TimelineConversationTurn>> =
            timeline_conversation_turns_with_reasoning_mode(
                &items,
                Some(AgentSessionState::Running),
                true,
                mode,
            )
            .into_iter()
            .map(Rc::new)
            .collect();
        assert_eq!(cache.as_ref(), &expected, "mode {mode:?}");

        let turn = cache.last().expect("the appended turn stays cached");
        assert_eq!(update.turn_id, turn.id);
        assert_eq!(
            streaming_timeline_row_body_len(turn, &state_cache.clone().unwrap()),
            Some(update.body_len)
        );
        assert!(update.previous_body_len < update.body_len);

        // A gap in the timeline tail must fall back to the full projection.
        assert!(
            append_agent_reasoning_deltas_to_cache(
                &mut cache,
                &mut state_cache,
                mode,
                Some(7),
                &updates,
            )
            .is_none()
        );
    }
}

/// A coalesced thought arrives as a revision of the row the view holds.
///
/// The store folds a thought's chunks onto one row, so the newest text
/// comes back at the sequence the run already has instead of the one above
/// it. The row's body is then the store's text — the whole accumulation —
/// and the append path must replace it rather than grow it again.
#[test]
fn a_coalesced_thought_revision_replaces_the_row_body() {
    for mode in [
        ReasoningDisplayMode::Timeline,
        ReasoningDisplayMode::LatestAtBottom,
    ] {
        let session_id = VibexSessionId::parse("session_reasoning_revision").unwrap();
        let question = timeline_item_with_payload(
            &session_id,
            1,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "question".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        );
        let run = timeline_item_with_payload(
            &session_id,
            2,
            TimelineSource::Agent,
            TimelinePayload::Reasoning(ReasoningPayload {
                text: "one two ".into(),
                is_final: false,
            }),
        );
        let mut timeline = TimelineModel::default();
        timeline.replace_authoritative(session_id.clone(), vec![question.clone(), run.clone()]);
        let projection = |items: &[TimelineItem]| {
            timeline_conversation_turns_with_reasoning_mode(
                items,
                Some(AgentSessionState::Running),
                true,
                mode,
            )
            .into_iter()
            .map(Rc::new)
            .collect::<Vec<Rc<TimelineConversationTurn>>>()
        };
        let mut cache: Rc<Vec<Rc<TimelineConversationTurn>>> = Rc::new(projection(&timeline.items));
        let render_cache = Rc::new(RefCell::new(cache.clone()));
        let active_turn_ptr = Rc::as_ptr(cache.last().expect("reasoning turn is cached"));

        let revision = TimelineItem {
            payload: TimelinePayload::Reasoning(ReasoningPayload {
                text: "one two three".into(),
                is_final: false,
            }),
            ..run.clone()
        };
        let events = [TimelineLiveEvent {
            session_id: session_id.clone(),
            sequence: 2,
            item: revision.clone(),
        }];
        assert!(
            reasoning_revision_replaces_the_run(&timeline.items, Some(2), &events),
            "the view holds the run as the one row the revision names"
        );
        let updates = agent_reasoning_delta_updates(&events)
            .expect("a revised thought is a reasoning delta at the row's own sequence");

        let mut state_cache = None;
        let update =
            with_detached_conversation_turns_render_cache(&mut cache, &render_cache, |cache| {
                append_agent_reasoning_deltas_to_cache(
                    cache,
                    &mut state_cache,
                    mode,
                    Some(2),
                    &updates,
                )
            })
            .expect("a coalesced revision is applied in place");
        assert_eq!(
            active_turn_ptr,
            Rc::as_ptr(cache.last().expect("revised turn stays cached")),
            "a revision must reuse the active turn allocation"
        );
        assert_eq!(
            update.body_len,
            "one two three".len(),
            "the row's body is the store's text, not the text grown again"
        );
        let turn = cache.last().expect("the revised turn stays cached");
        assert_eq!(turn.item_count, 2, "a revision is not another item");
        if mode == ReasoningDisplayMode::Timeline {
            assert_eq!(
                turn.process_rows.last().map(|row| row.last_sequence),
                Some(2),
                "the row keeps the sequence the store folded onto"
            );
        } else {
            assert_eq!(turn.live_status.as_deref(), Some("one two three"));
        }

        timeline.replace_authoritative(session_id.clone(), vec![question, revision]);
        let expected = projection(&timeline.items);
        assert_eq!(
            cache.as_ref(),
            &expected,
            "mode {mode:?}: the revision lands where a projection would"
        );
    }
}

#[test]
fn unread_completion_tracks_only_final_messages_from_background_sessions() {
    let selected_session_id = VibexSessionId::new();
    let background_session_id = VibexSessionId::new();
    let final_item = indexed_timeline_item(&background_session_id, 1, "done");
    let final_event = TimelineLiveEvent {
        session_id: background_session_id.clone(),
        sequence: final_item.sequence,
        item: final_item,
    };
    let streaming_item = timeline_item_with_payload(
        &background_session_id,
        2,
        TimelineSource::Agent,
        TimelinePayload::AgentMessage(AgentMessagePayload {
            text: "still working".into(),
            is_final: false,
        }),
    );
    let streaming_event = TimelineLiveEvent {
        session_id: background_session_id.clone(),
        sequence: streaming_item.sequence,
        item: streaming_item,
    };
    let mut unread = BTreeSet::new();
    let mut unread_counts = BTreeMap::new();
    let mut watermarks = BTreeMap::new();

    assert!(!update_unread_agent_completions(
        &mut unread,
        &mut unread_counts,
        &mut watermarks,
        Some(&selected_session_id),
        &[streaming_event]
    ));
    assert!(update_unread_agent_completions(
        &mut unread,
        &mut unread_counts,
        &mut watermarks,
        Some(&selected_session_id),
        std::slice::from_ref(&final_event)
    ));
    assert!(unread.contains(background_session_id.as_str()));
    assert_eq!(unread_counts.get(background_session_id.as_str()), Some(&1));
    assert!(!update_unread_agent_completions(
        &mut unread,
        &mut unread_counts,
        &mut watermarks,
        Some(&selected_session_id),
        std::slice::from_ref(&final_event)
    ));
    assert_eq!(unread_counts.get(background_session_id.as_str()), Some(&1));

    let second_final_item = indexed_timeline_item(&background_session_id, 5, "follow-up");
    assert!(update_unread_agent_completions(
        &mut unread,
        &mut unread_counts,
        &mut watermarks,
        Some(&selected_session_id),
        &[TimelineLiveEvent {
            session_id: background_session_id.clone(),
            sequence: second_final_item.sequence,
            item: second_final_item,
        }]
    ));
    assert_eq!(unread_counts.get(background_session_id.as_str()), Some(&2));

    assert!(mark_agent_session_read(
        &mut unread,
        &mut unread_counts,
        &background_session_id
    ));
    assert!(unread.is_empty());
    assert!(unread_counts.is_empty());

    let selected_item = indexed_timeline_item(&selected_session_id, 1, "visible");
    assert!(!update_unread_agent_completions(
        &mut unread,
        &mut unread_counts,
        &mut watermarks,
        Some(&selected_session_id),
        &[TimelineLiveEvent {
            session_id: selected_session_id.clone(),
            sequence: selected_item.sequence,
            item: selected_item,
        }]
    ));
    assert!(unread.is_empty());
    assert!(unread_counts.is_empty());

    // When no project session is actively viewed (e.g. while in Bots mode),
    // even a previously selected project session accumulates unread replies.
    let away_item = indexed_timeline_item(&selected_session_id, 2, "reply while in bots");
    assert!(update_unread_agent_completions(
        &mut unread,
        &mut unread_counts,
        &mut watermarks,
        None,
        &[TimelineLiveEvent {
            session_id: selected_session_id.clone(),
            sequence: away_item.sequence,
            item: away_item,
        }]
    ));
    assert!(unread.contains(selected_session_id.as_str()));
    assert_eq!(unread_counts.get(selected_session_id.as_str()), Some(&1));
}

/// A completion the reader watched end in the selected session is not news
/// once they switch away.
///
/// The live stream and the polling fallback both deliver the same committed
/// final answer, so the item that ended on screen arrives again after the
/// selection has moved. The replay is not a second completion, and badging
/// it left a dot on a session on which the reader had just seen the turn
/// finish.
#[test]
fn a_replayed_completion_watched_on_screen_does_not_badge_after_switching_away() {
    let watched_session_id = VibexSessionId::new();
    let other_session_id = VibexSessionId::new();
    let final_item = indexed_timeline_item(&watched_session_id, 7, "done");
    let final_event = TimelineLiveEvent {
        session_id: watched_session_id.clone(),
        sequence: final_item.sequence,
        item: final_item,
    };
    let mut unread = BTreeSet::new();
    let mut unread_counts = BTreeMap::new();
    let mut watermarks = BTreeMap::new();

    // The final answer lands while its session is the selected one, so it
    // is read by the fact of being on screen.
    assert!(!update_unread_agent_completions(
        &mut unread,
        &mut unread_counts,
        &mut watermarks,
        Some(&watched_session_id),
        std::slice::from_ref(&final_event)
    ));
    assert!(unread.is_empty());
    assert!(unread_counts.is_empty());

    // The reader switches away, and the poll replays the same item: no dot.
    assert!(!update_unread_agent_completions(
        &mut unread,
        &mut unread_counts,
        &mut watermarks,
        Some(&other_session_id),
        std::slice::from_ref(&final_event)
    ));
    assert!(unread.is_empty());
    assert!(unread_counts.is_empty());

    // A genuinely later turn in that session is news, so it badges.
    let later_item = indexed_timeline_item(&watched_session_id, 9, "second answer");
    assert!(update_unread_agent_completions(
        &mut unread,
        &mut unread_counts,
        &mut watermarks,
        Some(&other_session_id),
        &[TimelineLiveEvent {
            session_id: watched_session_id.clone(),
            sequence: later_item.sequence,
            item: later_item,
        }]
    ));
    assert!(unread.contains(watched_session_id.as_str()));
    assert_eq!(unread_counts.get(watched_session_id.as_str()), Some(&1));
}

#[test]
fn pending_user_requests_clear_only_when_the_session_answers_every_request() {
    let session_id = VibexSessionId::new();
    let first_request_id = RequestId::new();
    let second_request_id = RequestId::new();
    let request_event = |request_id: &RequestId, sequence: i64| TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence,
        item: timeline_item_with_payload(
            &session_id,
            sequence,
            TimelineSource::Provider,
            TimelinePayload::ElicitationRequest(vibex_core::ElicitationRequest {
                id: request_id.clone(),
                session_id: session_id.clone(),
                provider_request_id: None,
                tool_call_id: None,
                message: "Which environment?".into(),
                title: None,
                description: None,
                fields: Vec::new(),
                status: vibex_core::ElicitationRequestStatus::Pending,
                requested_at_ms: sequence,
            }),
        ),
    };
    let resolution_event = |request_id: &RequestId, sequence: i64| TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence,
        item: timeline_item_with_payload(
            &session_id,
            sequence,
            TimelineSource::User,
            TimelinePayload::ElicitationResolution(vibex_core::ElicitationResolution {
                request_id: request_id.clone(),
                session_id: session_id.clone(),
                action: ElicitationResolutionAction::Accept,
                answers: BTreeMap::new(),
                responder_device_id: None,
                resolved_at_ms: sequence,
            }),
        ),
    };
    let mut pending = BTreeMap::new();

    assert!(update_pending_user_requests(
        &mut pending,
        &[
            request_event(&first_request_id, 1),
            request_event(&second_request_id, 2)
        ]
    ));
    assert_eq!(pending.get(session_id.as_str()).map(BTreeSet::len), Some(2));
    assert!(!update_pending_user_requests(
        &mut pending,
        &[request_event(&second_request_id, 2)]
    ));
    assert!(update_pending_user_requests(
        &mut pending,
        &[resolution_event(&first_request_id, 3)]
    ));
    assert_eq!(pending.get(session_id.as_str()).map(BTreeSet::len), Some(1));
    assert!(update_pending_user_requests(
        &mut pending,
        &[resolution_event(&second_request_id, 4)]
    ));
    assert!(pending.is_empty());
    assert!(!update_pending_user_requests(
        &mut pending,
        &[resolution_event(&second_request_id, 4)]
    ));
}

/// A prompt the reader sends past a card supersedes it.
///
/// The row must stop asking for an answer the reader already typed over.
/// A steer is not a new prompt, so it leaves the live card in place.
#[test]
fn a_new_prompt_clears_the_previous_turns_unanswered_request() {
    let session_id = VibexSessionId::new();
    let request_id = RequestId::new();
    let request_event = TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: 1,
        item: timeline_item_with_payload(
            &session_id,
            1,
            TimelineSource::Provider,
            TimelinePayload::ElicitationRequest(vibex_core::ElicitationRequest {
                id: request_id.clone(),
                session_id: session_id.clone(),
                provider_request_id: None,
                tool_call_id: None,
                message: "Which environment?".into(),
                title: None,
                description: None,
                fields: Vec::new(),
                status: vibex_core::ElicitationRequestStatus::Pending,
                requested_at_ms: 1,
            }),
        ),
    };
    let prompt_event = |sequence: i64, delivery: UserMessageDelivery| TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence,
        item: timeline_item_with_payload(
            &session_id,
            sequence,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "keep going".into(),
                attachments: Vec::new(),
                delivery,
                ..Default::default()
            }),
        ),
    };

    let mut pending = BTreeMap::new();
    assert!(update_pending_user_requests(
        &mut pending,
        std::slice::from_ref(&request_event)
    ));
    assert!(pending.contains_key(session_id.as_str()));

    assert!(!update_pending_user_requests(
        &mut pending,
        &[prompt_event(2, UserMessageDelivery::Steer)]
    ));
    assert!(
        pending.contains_key(session_id.as_str()),
        "a steer joins the running turn and does not supersede its card"
    );

    assert!(update_pending_user_requests(
        &mut pending,
        &[prompt_event(3, UserMessageDelivery::Prompt)]
    ));
    assert!(
        pending.is_empty(),
        "a new prompt is the reader moving past the card"
    );
}

/// The persisted state breaks a tie the live index cannot resolve.
#[test]
fn an_unanswerable_request_does_not_pin_a_settled_row_to_needs_input() {
    let session_id = VibexSessionId::new();
    let mut pending = BTreeMap::new();
    pending.insert(
        session_id.as_str().to_string(),
        BTreeSet::from(["request_abandoned".to_string()]),
    );

    assert!(session_awaits_user_input(
        AgentSessionState::NeedsInput,
        &pending,
        session_id.as_str()
    ));
    assert!(session_awaits_user_input(
        AgentSessionState::Running,
        &pending,
        session_id.as_str()
    ));
    for settled in [
        AgentSessionState::Idle,
        AgentSessionState::Error,
        AgentSessionState::Closed,
        AgentSessionState::Archived,
    ] {
        assert!(
            !session_awaits_user_input(settled, &pending, session_id.as_str()),
            "a {settled:?} session cannot still be parked on a card"
        );
    }
    assert!(!session_awaits_user_input(
        AgentSessionState::Idle,
        &BTreeMap::new(),
        session_id.as_str()
    ));
}

#[test]
fn authoritative_timeline_reset_drops_requests_that_were_answered_while_lagged() {
    let session_id = VibexSessionId::new();
    let mut pending = BTreeMap::new();
    pending.insert(
        session_id.as_str().to_string(),
        BTreeSet::from(["request_stale".to_string()]),
    );

    reset_pending_user_requests(&mut pending, &session_id, &[]);
    assert!(pending.is_empty());

    let request = vibex_core::PermissionRequest {
        id: RequestId::new(),
        session_id: session_id.clone(),
        project_id: None,
        workspace_id: None,
        provider_request_id: None,
        risk_category: vibex_core::PermissionRiskCategory::Command,
        title: "execute".into(),
        details: Vec::new(),
        allowed_responses: vec![PermissionResponseKind::Approve],
        response_options: Vec::new(),
        status: vibex_core::PermissionRequestStatus::Pending,
        requested_at_ms: 1,
        expires_at_ms: None,
    };
    let request_id = request.id.clone();
    let item = timeline_item_with_payload(
        &session_id,
        1,
        TimelineSource::Provider,
        TimelinePayload::PermissionRequest(request),
    );
    reset_pending_user_requests(&mut pending, &session_id, std::slice::from_ref(&item));
    assert_eq!(
        pending.get(session_id.as_str()),
        Some(&BTreeSet::from([request_id.to_string()]))
    );
}

#[test]
fn workspace_status_prioritizes_running_errors_and_unread_completions() {
    let complete = vibex_desktop_model::WorkspaceAgentSummary::default();
    assert_eq!(
        sidebar_workspace_status(complete, false, false, false, false, false),
        SidebarWorkspaceStatus::Complete
    );
    assert_eq!(
        sidebar_workspace_status(complete, false, false, true, false, false),
        SidebarWorkspaceStatus::UnreadCompletion
    );
    assert_eq!(
        sidebar_workspace_status(
            vibex_desktop_model::WorkspaceAgentSummary {
                needs_input: 1,
                ..complete
            },
            false,
            false,
            true,
            false,
            false,
        ),
        SidebarWorkspaceStatus::NeedsInput
    );
    assert_eq!(
        sidebar_workspace_status(
            vibex_desktop_model::WorkspaceAgentSummary {
                failed: 1,
                ..complete
            },
            false,
            false,
            true,
            false,
            false,
        ),
        SidebarWorkspaceStatus::Error
    );
    assert_eq!(
        sidebar_workspace_status(
            vibex_desktop_model::WorkspaceAgentSummary {
                running: 1,
                ..complete
            },
            false,
            true,
            true,
            false,
            false,
        ),
        SidebarWorkspaceStatus::Running
    );
    assert_eq!(
        sidebar_workspace_status(complete, true, true, true, false, false),
        SidebarWorkspaceStatus::Running
    );
    // A locally dispatched turn is running work the authoritative summary
    // has not counted yet, so it outranks the previous turn's failure.
    assert_eq!(
        sidebar_workspace_status(
            vibex_desktop_model::WorkspaceAgentSummary {
                failed: 1,
                ..complete
            },
            false,
            false,
            false,
            false,
            true,
        ),
        SidebarWorkspaceStatus::Running
    );
    // A live approval or input request is a call to action, so it outranks
    // the progress spinner the summary still reports for the open turn.
    assert_eq!(
        sidebar_workspace_status(
            vibex_desktop_model::WorkspaceAgentSummary {
                running: 1,
                ..complete
            },
            false,
            false,
            false,
            true,
            false,
        ),
        SidebarWorkspaceStatus::NeedsInput
    );
    assert_eq!(
        sidebar_workspace_status(complete, true, true, false, true, false),
        SidebarWorkspaceStatus::NeedsInput
    );
    assert_eq!(
        sidebar_workspace_status(complete, false, false, false, true, true),
        SidebarWorkspaceStatus::NeedsInput
    );
}

#[test]
fn append_only_turn_projection_reuses_the_historical_prefix() {
    let (mut timeline, mut cache) = streaming_timeline_fixture();
    let historical_turn = cache[0].clone();
    let active_turn = cache[1].clone();
    let previous_key = ConversationTurnsCacheKey {
        session_id: timeline.session_id.clone(),
        timeline_revision: timeline.revision,
        item_count: timeline.items.len(),
        end_sequence: timeline.authoritative_end_sequence,
        session_state: Some(AgentSessionState::Running),
        agent_turn_pending: false,
        pending_edit: None,
        optimistic_messages: Vec::new(),
        reasoning_display_mode: ReasoningDisplayMode::LatestAtBottom,
        leading_turn_start: None,
    };
    let session_id = timeline.session_id.clone().unwrap();
    let item = timeline_item_with_payload(
        &session_id,
        5,
        TimelineSource::Agent,
        TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
            text_delta: "ing".into(),
            chunk_index: 1,
            phase: Some(AgentMessagePhase::FinalAnswer),
        }),
    );
    assert!(timeline.apply_live(TimelineLiveEvent {
        session_id,
        sequence: 5,
        item,
    }));
    let next_key = ConversationTurnsCacheKey {
        session_id: timeline.session_id.clone(),
        timeline_revision: timeline.revision,
        item_count: timeline.items.len(),
        end_sequence: timeline.authoritative_end_sequence,
        session_state: Some(AgentSessionState::Running),
        agent_turn_pending: false,
        pending_edit: None,
        optimistic_messages: Vec::new(),
        reasoning_display_mode: ReasoningDisplayMode::LatestAtBottom,
        leading_turn_start: None,
    };

    assert!(refresh_conversation_turns_cache_incrementally(
        &mut cache,
        &previous_key,
        &next_key,
        &timeline,
    ));
    assert!(Rc::ptr_eq(&cache[0], &historical_turn));
    assert!(!Rc::ptr_eq(&cache[1], &active_turn));
    assert_eq!(cache[1].conclusion_row.as_ref().unwrap().body, "streaming");
}

#[test]
fn pure_streaming_delta_updates_only_the_tail_and_rejects_sequence_gaps() {
    let (_, mut cache) = streaming_timeline_fixture();
    let historical_turn = cache[0].clone();
    let active_turn = cache[1].clone();
    let summary_before = ConversationTurnsSummary::from_turns(cache.as_slice());
    let mut state_cache = None;
    let updates = [AgentStreamingDeltaUpdate {
        item_id: "timeline_streaming_5".into(),
        sequence: 5,
        timestamp_ms: 5,
        text: "ing".into(),
        conclusion: true,
        runtime_attribution: None,
    }];

    let update = append_agent_streaming_deltas_to_cache(&mut cache, &mut state_cache, &updates)
        .expect("contiguous delta should use the tail fast path");
    assert!(Rc::ptr_eq(&cache[0], &historical_turn));
    assert!(!Rc::ptr_eq(&cache[1], &active_turn));
    assert_eq!(cache[1].conclusion_row.as_ref().unwrap().body, "streaming");
    assert_eq!(update.previous_body_len, "stream".len());
    assert_eq!(update.body_len, "streaming".len());
    assert_eq!(update.output_char_delta, "ing".chars().count());
    assert_eq!(state_cache.as_ref().unwrap().body_len, "streaming".len());
    let summary_after = ConversationTurnsSummary::from_turns(cache.as_slice());
    assert_eq!(
        summary_after.has_incomplete_turn, summary_before.has_incomplete_turn,
        "streaming body appends must not change turn completion state"
    );
    assert_eq!(
        summary_after.has_pending_permission, summary_before.has_pending_permission,
        "streaming body appends must not change permission state"
    );

    let body_before_gap = cache[1].conclusion_row.as_ref().unwrap().body.clone();
    let gap = [AgentStreamingDeltaUpdate {
        item_id: "timeline_streaming_7".into(),
        sequence: 7,
        timestamp_ms: 7,
        text: "gap".into(),
        conclusion: true,
        runtime_attribution: None,
    }];
    assert!(append_agent_streaming_deltas_to_cache(&mut cache, &mut state_cache, &gap).is_none());
    assert_eq!(
        cache[1].conclusion_row.as_ref().unwrap().body,
        body_before_gap
    );
}

#[test]
fn streaming_cache_updates_do_not_rescan_the_turn_history() {
    let source = crate::app::app_source();
    let live_batch = source
        .split_once("    fn apply_live_timeline_batch(")
        .and_then(|(_, tail)| tail.split_once("\n    fn apply_desktop_event("))
        .map(|(body, _)| body)
        .expect("timeline event batching should remain inspectable");
    assert_eq!(
        live_batch
            .matches("ConversationTurnsSummary::from_turns")
            .count(),
        0,
        "append-only stream updates must retain the cached summary"
    );

    let cached = source
        .split_once("    fn conversation_turns_cached(")
        .and_then(|(_, tail)| tail.split_once("\n    fn select_session("))
        .map(|(body, _)| body)
        .expect("conversation turn cache should remain inspectable");
    assert_eq!(
        cached
            .matches("ConversationTurnsSummary::from_turns")
            .count(),
        1,
        "full summary scans belong to cache rebuilds only"
    );
}

#[test]
fn pure_commentary_delta_updates_the_streaming_process_row() {
    let session_id = VibexSessionId::parse("session_streaming_commentary_cache").unwrap();
    let items = [
        timeline_item_with_payload(
            &session_id,
            1,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "inspect".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        ),
        timeline_item_with_payload(
            &session_id,
            2,
            TimelineSource::Agent,
            TimelinePayload::AgentMessageDelta(AgentMessageDeltaPayload {
                text_delta: "checking".into(),
                chunk_index: 0,
                phase: Some(AgentMessagePhase::Commentary),
            }),
        ),
    ];
    let turns = timeline_conversation_turns(&items, Some(AgentSessionState::Running), false);
    let mut cache = Rc::new(turns.into_iter().map(Rc::new).collect());
    let mut state_cache = None;
    let updates = [AgentStreamingDeltaUpdate {
        item_id: "timeline_commentary_3".into(),
        sequence: 3,
        timestamp_ms: 3,
        text: " files".into(),
        conclusion: false,
        runtime_attribution: None,
    }];

    let update = append_agent_streaming_deltas_to_cache(&mut cache, &mut state_cache, &updates)
        .expect("contiguous commentary should use the process-row fast path");
    let turn = cache.last().unwrap();
    assert!(turn.conclusion_row.is_none());
    assert_eq!(turn.process_rows.last().unwrap().body, "checking files");
    assert_eq!(
        timeline_streaming_agent_row(turn, &update.row_id)
            .unwrap()
            .body,
        "checking files"
    );
    assert_eq!(state_cache.as_ref().unwrap().row_id, update.row_id);
}

#[test]
fn streaming_markdown_snapshot_keeps_source_and_revision_in_sync() {
    let mut cache = BTreeMap::new();
    let mut row = TimelineRow {
        id: "agent:streaming-markdown".into(),
        kind: TimelineRowKind::AgentMessage,
        item_ids: vec!["timeline_1".into()],
        turn_id: Some("turn:streaming-markdown".into()),
        turn_item_count: 1,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: false,
        first_sequence: 1,
        last_sequence: 1,
        timestamp_ms: 1_700_000_000_000,
        title: "Agent".into(),
        body: "first".into(),
        streaming: true,
        collapsible: false,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: None,
        subagent_parent_ref: None,
        subagent_ref: None,
    };
    let started_at = Instant::now();
    let (first_source, first_sequence) = timeline_markdown_source_snapshot(
        &mut cache,
        row.id.as_str(),
        row.body.as_str(),
        row.last_sequence,
        row.streaming,
        started_at,
        false,
    );
    assert_eq!(first_source.as_ref(), "first");
    assert_eq!(first_sequence, 1);

    row.body.push_str(" chunk");
    row.last_sequence = 2;
    let (throttled_source, throttled_sequence) = timeline_markdown_source_snapshot(
        &mut cache,
        row.id.as_str(),
        row.body.as_str(),
        row.last_sequence,
        row.streaming,
        started_at + TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL / 2,
        true,
    );
    assert!(Arc::ptr_eq(&first_source, &throttled_source));
    assert_eq!(throttled_sequence, first_sequence);

    let (refreshed_source, refreshed_sequence) = timeline_markdown_source_snapshot(
        &mut cache,
        row.id.as_str(),
        row.body.as_str(),
        row.last_sequence,
        row.streaming,
        started_at + TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL,
        true,
    );
    assert_eq!(refreshed_source.as_ref(), "first chunk");
    assert_eq!(refreshed_sequence, 2);

    row.body.push_str(" final");
    row.last_sequence = 3;
    row.streaming = false;
    let (final_source, final_sequence) = timeline_markdown_source_snapshot(
        &mut cache,
        row.id.as_str(),
        row.body.as_str(),
        row.last_sequence,
        row.streaming,
        started_at + TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL,
        false,
    );
    assert_eq!(final_source.as_ref(), "first chunk final");
    assert_eq!(final_sequence, 3);

    row.body = "replacement".into();
    row.last_sequence = 4;
    row.streaming = true;
    let (replacement_source, replacement_sequence) = timeline_markdown_source_snapshot(
        &mut cache,
        row.id.as_str(),
        row.body.as_str(),
        row.last_sequence,
        row.streaming,
        started_at + TIMELINE_STREAMING_MARKDOWN_REFRESH_INTERVAL,
        false,
    );
    assert_eq!(replacement_source.as_ref(), "replacement");
    assert_eq!(replacement_sequence, 4);
}

#[test]
fn timeline_item_index_tracks_append_replace_and_session_switch() {
    let first_session = VibexSessionId::parse("session_index_first").unwrap();
    let first = indexed_timeline_item(&first_session, 1, "first");
    let second = indexed_timeline_item(&first_session, 2, "second");
    let first_id = first.id.to_string();
    let second_id = second.id.to_string();
    let mut timeline = TimelineModel::default();
    timeline.replace_authoritative(first_session.clone(), [first, second]);

    let mut index = TimelineItemIndex::default();
    index.sync(&timeline);
    assert_eq!(index.positions.get(&first_id), Some(&0));
    assert_eq!(index.positions.get(&second_id), Some(&1));

    let appended = indexed_timeline_item(&first_session, 3, "appended");
    let appended_id = appended.id.to_string();
    assert!(timeline.apply_live(TimelineLiveEvent {
        session_id: first_session.clone(),
        sequence: appended.sequence,
        item: appended,
    }));
    index.sync(&timeline);
    assert_eq!(index.positions.get(&appended_id), Some(&2));

    let replacement = indexed_timeline_item(&first_session, 2, "replacement");
    let replacement_id = replacement.id.to_string();
    assert!(timeline.apply_live(TimelineLiveEvent {
        session_id: first_session,
        sequence: replacement.sequence,
        item: replacement,
    }));
    index.sync(&timeline);
    assert!(!index.positions.contains_key(&second_id));
    assert_eq!(index.positions.get(&replacement_id), Some(&1));

    let next_session = VibexSessionId::parse("session_index_next").unwrap();
    let next = indexed_timeline_item(&next_session, 1, "next");
    let next_id = next.id.to_string();
    timeline.replace_authoritative(next_session, [next]);
    index.sync(&timeline);
    assert_eq!(index.positions.len(), 1);
    assert_eq!(index.positions.get(&next_id), Some(&0));
}

#[test]
fn composer_plan_identity_survives_updates_and_changes_for_a_new_plan() {
    let session_id = VibexSessionId::parse("session_plan_identity").unwrap();
    let item = |sequence, payload: TimelinePayload, source| TimelineItem {
        id: TimelineItemId::new(),
        session_id: session_id.clone(),
        sequence,
        timestamp_ms: sequence,
        source,
        kind: payload.kind(),
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload,
    };
    let step = |status| PlanStepPayload {
        title: "Implement".into(),
        status,
    };
    let mut items = vec![
        item(
            1,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "Implement".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
            TimelineSource::User,
        ),
        item(
            2,
            TimelinePayload::Plan(PlanPayload {
                title: "Initial plan".into(),
                steps: vec![step(PlanStepStatus::Running)],
            }),
            TimelineSource::Agent,
        ),
        item(
            3,
            TimelinePayload::TodoUpdate(TodoUpdatePayload {
                title: "Initial plan".into(),
                items: vec![step(PlanStepStatus::Completed)],
                raw_extension: None,
            }),
            TimelineSource::Agent,
        ),
    ];
    let updated_plan = current_agent_plan(&items).unwrap();
    let dismissed_identity = composer_plan_identity(&session_id, &updated_plan, &items);
    assert_eq!(dismissed_identity.plan_sequence, 2);

    items.push(item(
        4,
        TimelinePayload::Plan(PlanPayload {
            title: "Follow-up plan".into(),
            steps: vec![step(PlanStepStatus::Running)],
        }),
        TimelineSource::Agent,
    ));
    let new_plan = current_agent_plan(&items).unwrap();
    let new_identity = composer_plan_identity(&session_id, &new_plan, &items);

    assert_eq!(new_identity.plan_sequence, 4);
    assert_ne!(dismissed_identity, new_identity);
}

#[test]
fn conversation_turn_summary_uses_projected_turn_state() {
    let turn = |id: &str, complete: bool, pending_permission: bool| TimelineConversationTurn {
        id: id.into(),
        user_row: None,
        subagent_rows: Default::default(),
        process_rows: Vec::new(),
        process_activity_groups: Vec::new(),
        process_activity_groups_with_commands: Vec::new(),
        process_activity_groups_with_file_operations: Vec::new(),
        process_activity_groups_with_commands_and_file_operations: Vec::new(),
        live_status: None,
        conclusion_row: None,
        runtime_attribution: None,
        complete,
        failed: false,
        pending_permission,
        item_count: 0,
        started_at_ms: 0,
        ended_at_ms: complete.then_some(1),
        superseded: false,
    };
    let turns = [turn("complete", true, false), turn("active", false, true)];

    let summary = ConversationTurnsSummary::from_turns(&turns);

    assert!(summary.has_incomplete_turn);
    assert!(summary.has_pending_permission);
}

#[test]
fn process_collapses_by_default_when_conclusion_streaming_starts() {
    let mut turn = TimelineConversationTurn {
        id: "turn:streaming-conclusion".into(),
        user_row: None,
        subagent_rows: Default::default(),
        process_rows: Vec::new(),
        process_activity_groups: Vec::new(),
        process_activity_groups_with_commands: Vec::new(),
        process_activity_groups_with_file_operations: Vec::new(),
        process_activity_groups_with_commands_and_file_operations: Vec::new(),
        live_status: None,
        conclusion_row: Some(TimelineRow {
            id: "agent:streaming-conclusion".into(),
            kind: TimelineRowKind::AgentMessage,
            item_ids: vec!["timeline_1".into()],
            turn_id: Some("turn:streaming-conclusion".into()),
            turn_item_count: 1,
            turn_failed: false,
            turn_pending_permission: false,
            conclusion: true,
            first_sequence: 1,
            last_sequence: 1,
            timestamp_ms: 1_700_000_000_000,
            title: "Agent".into(),
            body: "Streaming".into(),
            streaming: true,
            collapsible: false,
            pending_permission: false,
            failed: false,
            runtime_attribution: None,
            file_path: None,
            subagent_parent_ref: None,
            subagent_ref: None,
        }),
        runtime_attribution: None,
        complete: false,
        failed: false,
        pending_permission: false,
        item_count: 1,
        started_at_ms: 1,
        ended_at_ms: Some(1),
        superseded: false,
    };

    assert!(!timeline_turn_process_expanded(&turn, None));
    assert!(timeline_turn_process_expanded(&turn, Some(true)));
    assert!(!show_agent_answer_actions(
        true,
        turn.conclusion_row.as_ref().unwrap()
    ));

    turn.conclusion_row.as_mut().unwrap().body = "   ".into();
    assert!(timeline_turn_conclusion_row(&turn).is_none());
    assert!(timeline_turn_process_expanded(&turn, None));
}

#[test]
fn agent_progress_labels_have_one_ascii_ellipsis() {
    assert_eq!(
        agent_progress_label("Planning targeted guide extraction", "Thinking..."),
        "Planning targeted guide extraction..."
    );
    assert_eq!(
        agent_progress_label("等待确认中", "思考中..."),
        "等待确认中..."
    );
    assert_eq!(
        agent_progress_label("Thinking...", "Thinking..."),
        "Thinking..."
    );
    assert_eq!(
        agent_progress_label("Inspecting…", "Thinking..."),
        "Inspecting..."
    );
    assert_eq!(
        agent_progress_label(
            "**Planning read-only diagnostic without task creation**",
            "Thinking..."
        ),
        "Planning read-only diagnostic without task creation..."
    );
    assert_eq!(agent_progress_label("**", "思考中..."), "思考中...");
    assert_eq!(agent_progress_label("   ", "思考中..."), "思考中...");
}

#[test]
fn agent_progress_tooltips_keep_the_full_plain_text() {
    let label = "**定逻辑，agent_message_phase 的行为，以及 manager 侧对 prompt 错误的处理。**";
    assert_eq!(
        agent_progress_tooltip(label, "Thinking..."),
        "定逻辑，agent_message_phase 的行为，以及 manager 侧对 prompt 错误的处理。"
    );
    assert_eq!(agent_progress_tooltip("   ", "思考中..."), "思考中...");
}

#[test]
fn one_progress_projection_names_the_turn_for_both_live_surfaces() {
    let row = |kind: TimelineRowKind, streaming: bool| TimelineRow {
        id: "row".to_string(),
        kind,
        item_ids: vec!["item".to_string()],
        turn_id: Some("turn:progress".to_string()),
        turn_item_count: 0,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: kind == TimelineRowKind::AgentMessage,
        first_sequence: 1,
        last_sequence: 1,
        timestamp_ms: 1_700_000_000_000,
        title: String::new(),
        body: String::new(),
        streaming,
        collapsible: false,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: None,
        subagent_parent_ref: None,
        subagent_ref: None,
    };
    let turn = |process_rows: Vec<TimelineRow>,
                conclusion_row: Option<TimelineRow>,
                live_status: Option<&str>,
                pending_permission: bool| TimelineConversationTurn {
        id: "turn:progress".to_string(),
        user_row: None,
        subagent_rows: Default::default(),
        process_rows,
        process_activity_groups: Vec::new(),
        process_activity_groups_with_commands: Vec::new(),
        process_activity_groups_with_file_operations: Vec::new(),
        process_activity_groups_with_commands_and_file_operations: Vec::new(),
        live_status: live_status.map(str::to_string),
        conclusion_row,
        runtime_attribution: None,
        complete: false,
        failed: false,
        pending_permission,
        item_count: 0,
        started_at_ms: 1_000,
        ended_at_ms: None,
        superseded: false,
    };
    let zh_cn = locale::ResolvedLocale::ZhCn;
    let en = locale::ResolvedLocale::En;

    // The runtime's own line is the most specific answer the timeline can
    // give, so the pending row reads it and closes it with the mark of work
    // still arriving.
    let reporting = turn(
        vec![row(TimelineRowKind::Reasoning, true)],
        None,
        Some("  read src/net/upload.rs  "),
        false,
    );
    assert_eq!(
        agent_generation_phase(&reporting),
        AgentGenerationPhase::Thinking
    );
    assert_eq!(
        agent_progress_label(&agent_live_progress_text(&reporting, zh_cn), "思考中..."),
        "read src/net/upload.rs..."
    );
    // The information bar above the composer names the phase from the fixed
    // vocabulary instead: the model's own words must never reach it.
    assert_eq!(agent_generation_status_label(&reporting, zh_cn), "思考中");
    assert_eq!(agent_generation_status_label(&reporting, en), "Thinking");

    // A turn that has not reported anything yet reads its phase on both
    // surfaces, the row closing it and the bar stating it plainly.
    let fresh = turn(vec![], None, None, false);
    assert_eq!(
        agent_generation_phase(&fresh),
        AgentGenerationPhase::Preparing
    );
    assert_eq!(
        agent_progress_label(&agent_live_progress_text(&fresh, zh_cn), "思考中..."),
        "准备中..."
    );
    assert_eq!(agent_generation_status_label(&fresh, zh_cn), "准备中");
    assert_eq!(agent_generation_status_label(&fresh, en), "Preparing");

    // A turn whose only status carries nothing visible — the runtime's
    // placeholder line — falls back to the phase on both surfaces.
    let blank_status = turn(vec![], None, Some("   "), false);
    assert_eq!(
        agent_progress_label(&agent_live_progress_text(&blank_status, zh_cn), "思考中..."),
        "思考中..."
    );
    assert_eq!(
        agent_generation_status_label(&blank_status, zh_cn),
        "思考中"
    );

    // Waiting on the reader replaces the phase on both, because nothing is
    // progressing until the request is answered. The bar states the phrase
    // without the mark, the row with it.
    let waiting = turn(vec![], None, Some("read src/net/upload.rs"), true);
    assert_eq!(
        agent_generation_phase(&waiting),
        AgentGenerationPhase::WaitingForApproval
    );
    assert_eq!(
        agent_progress_label(&agent_live_progress_text(&waiting, zh_cn), "思考中..."),
        "等待确认中..."
    );
    assert_eq!(agent_generation_status_label(&waiting, zh_cn), "等待确认中");
    assert_eq!(
        agent_generation_status_label(&waiting, en),
        "Waiting for confirmation"
    );

    // The bar's words are fixed and short, so the width a long runtime line
    // needs never reaches it; the timeline's row cuts what it draws and
    // keeps the mark at the end.
    let long = turn(vec![], None, Some(&"detailed activity ".repeat(8)), false);
    assert_eq!(agent_generation_status_label(&long, en), "Thinking");
    let row = agent_progress_label(&agent_live_progress_text(&long, en), "Thinking...");
    assert!(row.ends_with("..."));
    let drawn = truncate_agent_thinking_label(&row);
    assert_eq!(drawn.chars().count(), AGENT_THINKING_LABEL_MAX_CHARS);
    assert!(drawn.ends_with("..."));
}

#[test]
fn only_the_timeline_pending_row_closes_a_phase_with_an_ellipsis() {
    // The phase table is the vocabulary both surfaces share, so it carries
    // no mark of its own: the information bar draws these words as they
    // stand, and the timeline's pending row is the only surface that closes
    // them with the ellipsis meaning work is still arriving.
    let row = |kind: TimelineRowKind, streaming: bool| TimelineRow {
        id: "row".to_string(),
        kind,
        item_ids: vec!["item".to_string()],
        turn_id: Some("turn:progress".to_string()),
        turn_item_count: 0,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: kind == TimelineRowKind::AgentMessage,
        first_sequence: 1,
        last_sequence: 1,
        timestamp_ms: 1_700_000_000_000,
        title: String::new(),
        body: String::new(),
        streaming,
        collapsible: false,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: None,
        subagent_parent_ref: None,
        subagent_ref: None,
    };
    let turn = |process_rows: Vec<TimelineRow>,
                conclusion_row: Option<TimelineRow>,
                pending_permission: bool| TimelineConversationTurn {
        id: "turn:progress".to_string(),
        user_row: None,
        subagent_rows: Default::default(),
        process_rows,
        process_activity_groups: Vec::new(),
        process_activity_groups_with_commands: Vec::new(),
        process_activity_groups_with_file_operations: Vec::new(),
        process_activity_groups_with_commands_and_file_operations: Vec::new(),
        live_status: None,
        conclusion_row,
        runtime_attribution: None,
        complete: false,
        failed: false,
        pending_permission,
        item_count: 0,
        started_at_ms: 1_000,
        ended_at_ms: None,
        superseded: false,
    };
    // One turn per phase, each reaching its own arm of the projection.
    let phase_turn = |phase: AgentGenerationPhase| match phase {
        AgentGenerationPhase::Preparing => turn(vec![], None, false),
        AgentGenerationPhase::Thinking => {
            turn(vec![row(TimelineRowKind::Reasoning, true)], None, false)
        }
        AgentGenerationPhase::CallingTool => {
            turn(vec![row(TimelineRowKind::ToolCall, true)], None, false)
        }
        AgentGenerationPhase::Generating => turn(
            vec![],
            Some(row(TimelineRowKind::AgentMessage, true)),
            false,
        ),
        AgentGenerationPhase::WaitingForApproval => turn(vec![], None, true),
    };
    let zh_cn = locale::ResolvedLocale::ZhCn;

    for locale in [
        locale::ResolvedLocale::En,
        locale::ResolvedLocale::ZhCn,
        locale::ResolvedLocale::ZhTw,
    ] {
        for phase in [
            AgentGenerationPhase::Preparing,
            AgentGenerationPhase::Thinking,
            AgentGenerationPhase::CallingTool,
            AgentGenerationPhase::Generating,
        ] {
            let turn = phase_turn(phase);
            assert_eq!(
                agent_generation_phase(&turn),
                phase,
                "the fixture must land in the arm it is named for"
            );
            let word = agent_generation_phase_label(phase, locale);
            assert!(
                !word.ends_with("...") && !word.ends_with('…'),
                "{phase:?} in {locale:?} carries a mark the table must not: {word:?}"
            );
            // The row adds exactly one ASCII ellipsis and the bar adds none,
            // so neither surface doubles or drops the mark.
            assert_eq!(
                agent_progress_label(&agent_live_progress_text(&turn, locale), "思考中..."),
                format!("{word}...")
            );
            assert_eq!(agent_generation_status_label(&turn, locale), word);
        }
    }

    // Waiting on the reader is a stopped turn, not an in-progress one, so
    // the bar states it as the plain phrase it already was.
    assert_eq!(
        agent_generation_status_label(&phase_turn(AgentGenerationPhase::WaitingForApproval), zh_cn),
        "等待确认中"
    );
}

#[test]
fn agent_thinking_label_truncates_with_a_stable_ascii_ellipsis() {
    let label = truncate_agent_thinking_label(&"字符".repeat(40));
    assert_eq!(label.chars().count(), AGENT_THINKING_LABEL_MAX_CHARS);
    assert!(label.ends_with("..."));
    assert_eq!(
        truncate_agent_thinking_label("short status"),
        "short status"
    );
}

#[test]
fn a_live_window_lays_out_only_the_end_of_a_long_thought() {
    let short = "a short thought\n\nstill short";
    assert_eq!(vibex_ui::timeline::reasoning_window_tail(short), short);

    let mut body = String::new();
    for n in 0..400 {
        body.push_str(&format!("paragraph {n} of a long thought\n\n"));
    }
    let tail = vibex_ui::timeline::reasoning_window_tail(&body);
    assert!(body.ends_with(tail), "the window keeps the newest text");
    assert!(tail.len() <= vibex_ui::timeline::REASONING_WINDOW_TAIL_QUANTUM * 2);
    assert!(
        tail.starts_with("paragraph "),
        "the cut lands on a paragraph"
    );

    // A delta only appends to the window's source until the next quantum,
    // so the text view extends its document rather than reparsing it.
    let grown = format!("{body}and a few more words");
    let grown_tail = vibex_ui::timeline::reasoning_window_tail(&grown);
    assert!(grown_tail.starts_with(tail));

    let wide = "思考".repeat(4000);
    assert!(wide.ends_with(vibex_ui::timeline::reasoning_window_tail(&wide)));
}

#[test]
fn reasoning_source_parts_keep_the_first_line_for_the_disclosure_control() {
    assert_eq!(
        reasoning_source_parts("  First thought\r\n\r\nSecond thought"),
        ("  First thought", Some("Second thought")),
    );
    assert_eq!(
        reasoning_source_parts("\n\nOnly thought\r"),
        ("Only thought", None)
    );
    assert_eq!(
        reasoning_source_parts("Single thought"),
        ("Single thought", None)
    );
}

#[test]
fn shimmer_scan_reaches_each_glyph_and_falls_back_to_the_base_color() {
    let base = Hsla {
        h: 0.0,
        s: 0.0,
        l: 0.25,
        a: 0.75,
    };
    let glow = Hsla {
        h: 0.0,
        s: 0.0,
        l: 1.0,
        a: 1.0,
    };

    assert_eq!(shimmer_color(base, glow, 0.5, 0.5, 0.42), glow);
    assert_eq!(shimmer_color(base, glow, 0.0, 1.0, 0.42), base);
    let start = shimmer_scan_position(0.0, 0.0, 1.0);
    let end = shimmer_scan_position(0.999 / SHIMMER_SCAN_PASSES, 0.0, 1.0);
    assert_eq!(start, -0.5);
    assert_eq!(end, 1.5);
    assert_eq!(shimmer_color(base, glow, 0.0, start, 0.42), base);
    assert_eq!(shimmer_color(base, glow, 1.0, end, 0.42), base);
}

#[test]
fn agent_thinking_indicator_shimmers_without_scrolling_and_hints_only_when_given_one() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("fn render_agent_thinking_indicator(")
        .and_then(|(_, tail)| tail.split_once("\nfn tool_card_projection("))
        .map(|(body, _)| body)
        .expect("thinking indicator renderer should remain inspectable");

    assert!(renderer.contains("ShimmerText::new(label)"));
    assert!(renderer.contains("truncate_agent_thinking_label(label)"));
    assert!(renderer.contains("TIMELINE_SHIMMER_SWEEP"));
    assert!(renderer.contains("TIMELINE_SHIMMER_SPREAD"));
    assert!(!renderer.contains("ScrollHandle"));
    assert!(!renderer.contains("set_offset"));
    assert!(!renderer.contains("overflow_x_scroll"));
    // The hint is opt-in: only a caller that passes one gets a hover.
    assert!(renderer.contains("tooltip: Option<&str>"));
    assert!(renderer.contains("when_some(tooltip"));
    assert!(renderer.contains("Tooltip::new(tooltip.clone())"));
    // A collapsed thought never surfaces its full body on hover: the
    // preview is the shape, and the row's chevron carries the only hint.
    let production = source
        .split_once("\n#[cfg(test)]\nmod tests {")
        .map(|(body, _)| body)
        .unwrap_or(source);
    // Matched against whitespace-normalized source: the call is written
    // across several lines, and rustfmt decides where the breaks fall.
    let production_flat = production.split_whitespace().collect::<Vec<_>>().join(" ");
    assert_eq!(
        production_flat
            .match_indices(
                "render_agent_thinking_indicator( &row_id, &summary.preview, None, live,"
            )
            .count(),
        2,
        "both collapsed reasoning surfaces must pass no tooltip"
    );
    assert!(!production.contains("summary.tooltip"));
    // The sweep repeats for as long as it is mounted, so it only runs for a
    // turn that is actually in flight. A row's `streaming` flag outlives an
    // interrupted turn, and a shimmer left running there kept every pane
    // holding that session repainting at frame rate. The frame gate adds
    // the second reason: a sweep that keeps asking for frames a late
    // timeline cannot deliver on time.
    assert!(renderer.contains("let body: AnyElement = if live && live_labels_animate {"));
    assert_eq!(
        production
            .matches("let live = self.borrowed_session_turn_is_live();")
            .count(),
        3,
        "every shimmer site must ask whether the turn is actually live"
    );
    let live = source
        .split_once("    fn borrowed_session_turn_is_live(")
        .and_then(|(_, tail)| tail.split_once("\n    fn live_turn_pending("))
        .map(|(body, _)| body)
        .expect("the live-turn helper should remain inspectable");
    assert!(live.contains("agent_turn_is_active"));
    assert!(live.contains("self.live_agent_session_state()"));
}

#[test]
fn generic_tool_activity_icons_follow_tool_semantics() {
    assert_eq!(
        generic_tool_activity_icon("read_file", "Read files"),
        ProcessActivityIcon::FileRead
    );
    assert_eq!(
        generic_tool_activity_icon("read_file", "Ran a command while reading"),
        ProcessActivityIcon::FileRead
    );
    assert_eq!(
        generic_tool_activity_icon("execute", "Ran commands"),
        ProcessActivityIcon::Command
    );
    assert_eq!(
        generic_tool_activity_icon("list_directory", "Listed files"),
        ProcessActivityIcon::Directory
    );
    assert_eq!(
        generic_tool_activity_icon("grep", "Searched for ProviderEvent"),
        ProcessActivityIcon::Search
    );
    assert_eq!(
        generic_tool_activity_icon("apply_patch", "Updated app.rs"),
        ProcessActivityIcon::FileEdit
    );
    for tool_name in ["update_plan", "todo_update", "TodoWrite", "write_todos"] {
        assert_eq!(
            generic_tool_activity_icon(tool_name, "Updated implementation steps"),
            ProcessActivityIcon::Todo
        );
    }
    assert_eq!(
        generic_tool_activity_icon("mcp", "Called external integration"),
        ProcessActivityIcon::Integration
    );
}

#[test]
fn generic_edit_and_todo_calls_project_a_diff_and_a_checklist() {
    let row = projection_test_row(TimelineRowKind::ToolCall);
    let tool = |name: &str, summary: &str, input: serde_json::Value| {
        vibex_core::TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
            tool_call_id: "call".to_string(),
            tool_name: name.to_string(),
            status: vibex_core::ToolCallStatus::Completed,
            summary: summary.to_string(),
            input_summary: Some(input.to_string()),
            output_summary: None,
            raw_extension: None,
        })
    };
    let edit = tool(
        "edit",
        "Edit src/lib.rs",
        serde_json::json!({"file_path": "src/lib.rs", "old_string": "a", "new_string": "b"}),
    );
    let projection = tool_card_projection(&row, Some(&edit));
    let operation = projection
        .file_operation
        .as_deref()
        .expect("an edit is a file change");
    assert!(file_operation_has_diff(operation));
    let preview = agent_file_operation_diff_preview(operation);
    assert_eq!((preview.added_lines, preview.removed_lines), (1, 1));

    let todos = tool(
        "think",
        "Update plan",
        serde_json::json!({"todos": [{"content": "Ship", "status": "in_progress"}]}),
    );
    let projection = tool_card_projection(&row, Some(&todos));
    assert!(projection.file_operation.is_none());
    assert_eq!(
        projection.details.first(),
        Some(&ToolCardDetailBlock::Rows {
            rows: vec![("running".to_string(), "Ship".to_string())]
        })
    );
}

#[test]
fn command_payload_projects_a_terminal_detail_block() {
    let row = projection_test_row(TimelineRowKind::Command);
    let payload = vibex_core::TimelinePayload::Command(vibex_core::CommandPayload {
        command: "cargo test -p vibex-desktop".to_string(),
        cwd: Some("/repo".to_string()),
        status: vibex_core::CommandStatus::Completed,
        exit_code: Some(0),
        output_summary: Some("test result: ok".to_string()),
        raw_extension: None,
    });
    let projection = tool_card_projection(&row, Some(&payload));
    assert_eq!(projection.details.len(), 1);
    match &projection.details[0] {
        ToolCardDetailBlock::Terminal {
            command,
            cwd,
            output,
            exit_code,
            failed,
            in_progress,
        } => {
            assert_eq!(command, "cargo test -p vibex-desktop");
            assert_eq!(cwd.as_deref(), Some("/repo"));
            assert_eq!(output.as_deref(), Some("test result: ok"));
            assert_eq!(*exit_code, Some(0));
            assert!(!failed);
            assert!(!in_progress);
        }
        other => panic!("expected terminal block, got {other:?}"),
    }
    assert!(projection.details[0].estimated_height(72) > 24.0);
}

#[test]
fn tool_call_payload_projects_readable_arguments_and_output() {
    let row = projection_test_row(TimelineRowKind::ToolCall);
    let payload = vibex_core::TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
        tool_call_id: "call:1".to_string(),
        tool_name: "read_file".to_string(),
        status: vibex_core::ToolCallStatus::Completed,
        summary: "Read app.rs".to_string(),
        input_summary: Some("{\"path\": \"app.rs\"}".to_string()),
        output_summary: Some("fn main() {}".to_string()),
        raw_extension: None,
    });
    let projection = tool_card_projection(&row, Some(&payload));
    assert_eq!(
        projection.details,
        vec![
            ToolCardDetailBlock::Invocation {
                value: "app.rs".to_string(),
                raw: "{\"path\": \"app.rs\"}".to_string(),
            },
            ToolCardDetailBlock::Mono {
                label: locale::text("Output", "输出", "輸出").to_string(),
                value: "fn main() {}".to_string(),
            },
        ]
    );
}

/// A command an Agent ran itself settles as a tool call: a failure shows
/// its exit status, and a file change shows the Agent's own rendering of
/// its result.
#[test]
fn tool_call_projection_shows_a_failed_exit_and_the_display_output() {
    let row = projection_test_row(TimelineRowKind::ToolCall);
    let extension = vibex_core::AgentEventRawExtension::new(
        Vec::new(),
        Some("{\"command\":\"cargo test\"}".to_string()),
        Some(
            vibex_core::AgentEventRawOutput::new(
                vibex_core::AgentEventRawOutputMode::Snapshot,
                "test failed",
            )
            .0,
        ),
        Vec::new(),
        std::collections::BTreeMap::from([("exit_code".to_string(), "101".to_string())]),
        false,
    );
    let payload = vibex_core::TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
        tool_call_id: "call:1".to_string(),
        tool_name: "execute".to_string(),
        status: vibex_core::ToolCallStatus::Failed,
        summary: "cargo test".to_string(),
        input_summary: None,
        output_summary: None,
        raw_extension: Some(extension),
    });
    let projection = tool_card_projection(&row, Some(&payload));
    assert!(
        projection.details.contains(&ToolCardDetailBlock::Text {
            label: locale::text("Exit code", "退出码", "結束代碼").to_string(),
            value: "101".to_string(),
            accent: false,
        }),
        "{:?}",
        projection.details
    );

    let row = projection_test_row(TimelineRowKind::FileOperation);
    let path = "apps/desktop/src/app.rs";
    let payload = vibex_core::TimelinePayload::FileOperation(vibex_core::FileOperationPayload {
        operation: vibex_core::FileOperationKind::Edit,
        path: path.to_string(),
        summary: path.to_string(),
        old_text: None,
        new_text: None,
        patch: None,
        raw_extension: Some(
            vibex_core::AgentEventRawExtension::new(
                Vec::new(),
                None,
                None,
                Vec::new(),
                Default::default(),
                false,
            )
            .with_display_output(Some("Applied 2 edits".to_string())),
        ),
    });
    let projection = tool_card_projection(&row, Some(&payload));
    assert_eq!(
        projection.details,
        vec![ToolCardDetailBlock::File {
            path: path.to_string(),
            summary: Some("Applied 2 edits".to_string()),
        }]
    );
}

#[test]
fn web_search_payload_projects_a_search_field_block() {
    let row = projection_test_row(TimelineRowKind::WebSearch);
    let payload = vibex_core::TimelinePayload::WebSearch(vibex_core::WebSearchPayload {
        query: "gpui scroll handling".to_string(),
        status: vibex_core::ToolCallStatus::Completed,
        result_summary: Some("Found 3 relevant pages.".to_string()),
        raw_extension: None,
    });
    let projection = tool_card_projection(&row, Some(&payload));
    assert_eq!(
        projection.details,
        vec![ToolCardDetailBlock::Search {
            query: "gpui scroll handling".to_string(),
            result: Some("Found 3 relevant pages.".to_string()),
            failed: false,
        }]
    );
}

#[test]
fn file_operation_payload_projects_a_file_path_block() {
    let row = projection_test_row(TimelineRowKind::FileOperation);
    let payload = vibex_core::TimelinePayload::FileOperation(vibex_core::FileOperationPayload {
        operation: vibex_core::FileOperationKind::Edit,
        path: "apps/desktop/src/app.rs".to_string(),
        summary: "Replaced the expanded detail renderer.".to_string(),
        old_text: None,
        new_text: None,
        patch: None,
        raw_extension: None,
    });
    let projection = tool_card_projection(&row, Some(&payload));
    assert_eq!(
        projection.details,
        vec![ToolCardDetailBlock::File {
            path: "apps/desktop/src/app.rs".to_string(),
            summary: Some("Replaced the expanded detail renderer.".to_string()),
        }]
    );
}

#[test]
fn todo_update_payload_projects_status_rows() {
    let row = projection_test_row(TimelineRowKind::TodoUpdate);
    let payload = vibex_core::TimelinePayload::TodoUpdate(vibex_core::TodoUpdatePayload {
        title: "Plan".to_string(),
        items: vec![
            vibex_core::PlanStepPayload {
                title: "Render terminal card".to_string(),
                status: vibex_core::PlanStepStatus::Completed,
            },
            vibex_core::PlanStepPayload {
                title: "Measure heights".to_string(),
                status: vibex_core::PlanStepStatus::Pending,
            },
        ],
        raw_extension: None,
    });
    let projection = tool_card_projection(&row, Some(&payload));
    assert_eq!(
        projection.details,
        vec![ToolCardDetailBlock::Rows {
            rows: vec![
                ("completed".to_string(), "Render terminal card".to_string()),
                ("pending".to_string(), "Measure heights".to_string()),
            ],
        }]
    );
}

#[test]
fn session_search_normalizes_queries_and_centers_unicode_excerpts() {
    assert_eq!(
        normalized_session_search_query("  Search \n 会话  "),
        "search 会话"
    );
    let text = format!("{}目标会话内容{}", "前".repeat(120), "后".repeat(120));
    let excerpt = session_search_excerpt(&text, "目标会话内容").expect("query should match");

    assert!(excerpt.starts_with("..."));
    assert!(excerpt.ends_with("..."));
    assert!(excerpt.contains("目标会话内容"));
    assert!(excerpt.chars().count() <= SESSION_SEARCH_EXCERPT_MAX_CHARS + 6);
    assert!(session_search_excerpt(&text, "not present").is_none());
}

#[test]
fn conversation_find_registers_local_search_navigation_and_focus_order() {
    let source = crate::app::app_source();
    let shortcuts = source
        .split_once("const FOUNDATION_SHORTCUTS")
        .and_then(|(_, tail)| tail.split_once("fn shortcut_action_label"))
        .map(|(body, _)| body)
        .expect("foundation shortcuts should remain inspectable");
    assert!(shortcuts.contains("(\"open_conversation_find\", \"cmd-f\")"));

    let workbench = source
        .split_once(".id(\"vibex-foundation\")")
        .and_then(|(_, tail)| tail.split_once(".on_drag_move("))
        .map(|(body, _)| body)
        .expect("workbench keyboard handlers should remain inspectable");
    assert!(workbench.contains(".capture_key_down("));
    assert!(workbench.contains("modifiers.control || modifiers.platform"));
    assert!(workbench.contains("this.open_conversation_find(window, cx)"));

    // Find follows the keyboard. The file editor binds the same chord for
    // its own find, but this workbench's binding is registered after the
    // component's and therefore outranks it, so the editor has to be asked
    // first or the conversation's find opens over the file being read.
    let opener = source
        .split_once("    fn open_conversation_find(")
        .and_then(|(_, tail)| tail.split_once("\n    fn close_conversation_find("))
        .map(|(body, _)| body)
        .expect("conversation find opener should remain inspectable");
    let delegate = opener
        .find("workbench.open_focused_editor_find(window, cx)")
        .expect("the opener should offer the chord to the focused editor");
    let context = opener
        .find("if !self.conversation_context_active() {")
        .expect("the opener should still require a conversation");
    assert!(delegate < context);

    let renderer = source
        .split_once("    fn render_conversation_find(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_timeline_turn("))
        .map(|(body, _)| body)
        .expect("conversation find renderer should remain inspectable");
    let input = renderer
        .find("Input::new(&self.conversation_find)")
        .expect("find input should render");
    let previous = renderer
        .find("Button::new(\"conversation-find-previous\")")
        .expect("previous control should render");
    let next = renderer
        .find("Button::new(\"conversation-find-next\")")
        .expect("next control should render");
    let close = renderer
        .find("Button::new(\"conversation-find-close\")")
        .expect("close control should render");
    assert!(input < previous && previous < next && next < close);
    assert!(renderer.contains("self.conversation_find_matches(cx).len()"));

    let highlights = source
        .split_once("    fn session_search_highlight_for_rows")
        .and_then(|(_, tail)| tail.split_once("\n    fn session_search_highlighted_row_text"))
        .map(|(body, _)| body)
        .expect("timeline highlighting should remain inspectable");
    assert!(highlights.contains("self.conversation_find_open"));
    assert!(highlights.contains("session_search_match_ranges"));
    // Tool activity is not searchable, so a query that only appears in it
    // must not tint the row.
    assert!(highlights.contains("timeline_row_is_search_text(row.kind)"));
    // A group pane highlights only when it is the conversation the bar
    // searches, which is the one the borrowed view belongs to.
    assert!(
        highlights
            .contains("self.timeline.session_id.as_ref() == self.selected_session_id.as_ref()")
    );

    let reveal = source
        .split_once("    fn highlight_session_search_rows(")
        .and_then(|(_, tail)| tail.split_once("\n    fn session_search_reveal_pending_for_rows("))
        .map(|(body, _)| body)
        .expect("timeline reveal wrapper should remain inspectable");
    // The wrapper exists to scroll the active match into view; it must not
    // paint a background, which used to bury the keyword in a yellow block.
    assert!(!reveal.contains(".bg("));
    assert!(reveal.contains(".on_prepaint("));
}

/// A Claude subagent card opens and closes through the disclosure path, and
/// every fingerprint that decides whether a turn's cached view, its layout
/// or a measured height still holds moves with the card and with the rows
/// nested under it. A settled turn otherwise kept the view it cached with
/// the card closed, and a running one kept the launching row's old height.
#[gpui::test]
fn subagent_card_disclosure_and_nested_rows_move_every_turn_fingerprint(cx: &mut TestAppContext) {
    struct SubagentCardProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for SubagentCardProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.update(gpui_component::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let workbench = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        SubagentCardProbe { workbench }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());
    let row = |id: &str, sequence: i64, parent: Option<&str>, launches: Option<&str>| TimelineRow {
        id: id.into(),
        kind: TimelineRowKind::ToolCall,
        item_ids: vec![format!("timeline_{sequence}")],
        turn_id: Some("turn:subagent".into()),
        turn_item_count: 0,
        turn_failed: false,
        turn_pending_permission: false,
        conclusion: false,
        first_sequence: sequence,
        last_sequence: sequence,
        timestamp_ms: sequence,
        title: "Read".into(),
        body: "src/protocol.rs".into(),
        streaming: false,
        collapsible: true,
        pending_permission: false,
        failed: false,
        runtime_attribution: None,
        file_path: None,
        subagent_parent_ref: parent.map(str::to_string),
        subagent_ref: launches.map(str::to_string),
    };
    let mut turn = TimelineConversationTurn {
        id: "turn:subagent".into(),
        user_row: None,
        subagent_rows: BTreeMap::from([(
            "ref_a".to_string(),
            vec![row("tool:read:3", 3, Some("ref_a"), None)],
        )]),
        process_rows: vec![row("tool:agent:2", 2, None, Some("ref_a"))],
        process_activity_groups: Vec::new(),
        process_activity_groups_with_commands: Vec::new(),
        process_activity_groups_with_file_operations: Vec::new(),
        process_activity_groups_with_commands_and_file_operations: Vec::new(),
        live_status: None,
        conclusion_row: None,
        runtime_attribution: None,
        complete: true,
        superseded: false,
        failed: false,
        pending_permission: false,
        item_count: 3,
        started_at_ms: 1,
        ended_at_ms: Some(3),
    };
    let fingerprints = |view: &mut VibexWorkbench,
                        turn: &TimelineConversationTurn,
                        cx: &mut Context<VibexWorkbench>| {
        [
            view.timeline_turn_shape_key(turn, None),
            view.timeline_turn_layout_signature_uncached(turn, None),
            view.settled_timeline_turn_fingerprint(turn, 0, 1, px(20.0), None, cx),
            view.settled_timeline_turn_geometry_fingerprint(turn, 0, 1, cx),
            view.timeline_process_units(turn)[0].revision as u64,
        ]
    };
    let assert_all_moved = |before: [u64; 5], after: [u64; 5], what: &str| {
        let names = [
            "shape key",
            "layout signature",
            "settled fingerprint",
            "settled geometry fingerprint",
            "launching unit revision",
        ];
        for ((before, after), name) in before.iter().zip(after.iter()).zip(names) {
            assert_ne!(before, after, "{what} should move the {name}");
        }
    };

    workbench.update(cx, |view, cx| {
        let closed = fingerprints(view, &turn, cx);
        assert_eq!(
            closed,
            fingerprints(view, &turn, cx),
            "stable when unchanged"
        );

        view.set_timeline_disclosure(timeline_subagent_card_key("ref_a"), Some(&turn.id), true);
        assert!(view.timeline_subagent_card_expanded("ref_a"));
        let open = fingerprints(view, &turn, cx);
        assert_all_moved(closed, open, "opening the card");

        turn.subagent_rows.get_mut("ref_a").unwrap().push(row(
            "tool:grep:4",
            4,
            Some("ref_a"),
            None,
        ));
        let grown = fingerprints(view, &turn, cx);
        assert_all_moved(open, grown, "a row landing under the card");

        view.set_timeline_disclosure("tool:grep:4".into(), Some(&turn.id), true);
        let nested_open = fingerprints(view, &turn, cx);
        assert_all_moved(grown, nested_open, "a nested row's own disclosure");
    });
}

/// Closing find takes the keyword tint off the surfaces it painted.
///
/// A close forgets the query and the search it stood for in the same step,
/// so the surface's `searched` bookkeeping is already empty when the
/// highlight refresh runs. It cannot be what decides whether there is
/// anything to clear: the retained text view still paints the hits from
/// the previous frame, and only an explicit clear takes them off.
#[gpui::test]
fn closing_find_clears_the_highlight_left_on_a_markdown_surface(cx: &mut TestAppContext) {
    struct FindHighlightProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for FindHighlightProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.update(gpui_component::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        FindHighlightProbe { workbench }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());
    let state = workbench.update(cx, |workbench, cx| {
        let state = cx.new(|cx| TextViewState::markdown("alpha beta", cx));
        let observed = cx.observe(&state, |_, _, _| {});
        workbench.markdown_text_states.insert(
            "find-highlight-probe".to_owned(),
            MarkdownTextState {
                state: state.clone(),
                _observed: observed,
                source: Arc::from("alpha beta"),
                prepared_source: Arc::from("alpha beta"),
                prepared_edits: Vec::new(),
                streaming: false,
                // The close already dropped both the query and the search
                // bookkeeping; the surface itself still paints the hits.
                query: None,
                active: false,
                searched: None,
                owner_turn_id: None,
                last_committed: state.read(cx).rendered_text(),
                parse_pending: false,
                parse_generation: 0,
                last_painted: 0,
            },
        );
        state
    });
    cx.run_until_parked();
    assert_eq!(
        state.read_with(cx, |state, _| state
            .rendered_text()
            .as_str()
            .trim_end()
            .to_owned()),
        "alpha beta",
        "the probe surface should parse before the highlight is set"
    );
    cx.update(|_, cx| {
        state.update(cx, |state, cx| {
            state
                .set_range_highlights([RangeHighlight::new(0..5, cx.theme().warning)], cx)
                .expect("the probe text indexes the range");
        });
    });

    let notifications = Rc::new(Cell::new(0));
    let observed = notifications.clone();
    let _subscription = workbench.update(cx, |_, cx| {
        cx.observe(&state, move |_, _, _| {
            observed.set(observed.get() + 1);
        })
    });
    workbench.update(cx, |workbench, cx| {
        workbench.refresh_markdown_search_highlights(
            &MarkdownSurfaceOwner::BorrowedView,
            "find-highlight-probe",
            cx,
        );
    });

    assert!(
        notifications.get() > 0,
        "a surface whose query went away has to clear the highlight it still paints"
    );
}

#[test]
fn session_search_match_ranges_highlight_all_case_insensitive_unicode_matches() {
    let text = "Alpha alpha İSTANBUL";
    let matches = session_search_match_ranges(text, "ALPHA")
        .into_iter()
        .map(|range| &text[range])
        .collect::<Vec<_>>();
    assert_eq!(matches, ["Alpha", "alpha"]);

    let unicode_match = session_search_match_ranges(text, "i")
        .into_iter()
        .next()
        .expect("lowercase expansion should map back to the original character");
    assert_eq!(&text[unicode_match], "İ");
}

#[test]
fn session_search_match_ranges_search_in_place_when_folding_cannot_move_offsets() {
    // ASCII documents are matched case-insensitively without folding a
    // copy of the text.
    let text = "Read the README, then read the docs";
    let matches = session_search_match_ranges(text, "read")
        .into_iter()
        .map(|range| &text[range])
        .collect::<Vec<_>>();
    assert_eq!(matches, ["Read", "READ", "read"]);

    let limited = session_search_match_ranges_with_limit(text, "read", 2);
    assert_eq!(limited.len(), 2);

    // Case-less documents fold to themselves, so they match in place too.
    let text = "会话搜索索引: 搜索会话和消息内容";
    let matches = session_search_match_ranges(text, "搜索")
        .into_iter()
        .map(|range| &text[range])
        .collect::<Vec<_>>();
    assert_eq!(matches, ["搜索", "搜索"]);
}

#[test]
fn compact_session_search_text_collapses_whitespace_without_a_word_vector() {
    assert_eq!(compact_session_search_text("  a\n\n b\tc  "), "a b c");
    assert_eq!(compact_session_search_text("   "), "");
}

#[test]
fn session_search_reveal_delta_scrolls_the_match_just_into_view() {
    let viewport = Bounds::new(point(px(0.0), px(100.0)), size(px(600.0), px(400.0)));
    let row =
        |top: f32, height: f32| Bounds::new(point(px(0.0), px(top)), size(px(600.0), px(height)));

    // Already visible, including inside the reveal margin: nothing moves,
    // and a row that fits ignores where inside it the keyword sits.
    for aim in [0.0, 0.5, 1.0] {
        assert_eq!(
            session_search_reveal_delta(row(200.0, 60.0), viewport, aim),
            px(0.0)
        );
        assert_eq!(
            session_search_reveal_delta(row(130.0, 60.0), viewport, aim),
            px(0.0)
        );
    }

    // Above the viewport scrolls down, below it scrolls up, and both land
    // the row on the margin rather than on the edge.
    assert_eq!(
        session_search_reveal_delta(row(40.0, 60.0), viewport, 0.0),
        px(84.0)
    );
    assert_eq!(
        session_search_reveal_delta(row(470.0, 60.0), viewport, 0.0),
        px(-54.0)
    );

    // A row taller than the viewport cannot be shown whole, so the reveal
    // aims the keyword at the upper quarter of the viewport: the estimate
    // is where the match sits in the row's text.
    assert_eq!(
        session_search_reveal_delta(row(300.0, 900.0), viewport, 0.0),
        px(-88.0)
    );
    assert_eq!(
        session_search_reveal_delta(row(300.0, 900.0), viewport, 0.5),
        px(-538.0)
    );
    assert_eq!(
        session_search_reveal_delta(row(300.0, 900.0), viewport, 1.0),
        px(-988.0)
    );
}

#[test]
fn session_search_match_aim_measures_characters_not_bytes() {
    // "目标" starts two characters into a six-character row, but two bytes
    // into a ten-byte one: the aim has to follow the characters, or a CJK
    // row would reveal the wrong line.
    let text = "ab目标cd";
    assert!((session_search_match_aim(text, "目标", 0) - 1.0 / 3.0).abs() < 1e-6);
    assert_eq!(session_search_match_aim(text, "ab", 0), 0.0);
    assert_eq!(session_search_match_aim(text, "missing", 0), 0.0);
    assert_eq!(session_search_match_aim("", "目标", 0), 0.0);
}

#[test]
fn session_search_match_aim_walks_the_ordinal_through_one_row() {
    // Two hits in one row aim at different lines, so stepping to the next
    // match moves inside a message instead of standing still on its first
    // occurrence.
    let text = "目标一二三四五六七八九十目标";
    let first = session_search_match_aim(text, "目标", 0);
    let second = session_search_match_aim(text, "目标", 1);
    assert_eq!(first, 0.0);
    assert!(second > 0.7, "second hit should sit near the end: {second}");

    // An ordinal past the row's hits falls back to the first one rather
    // than dropping the highlight.
    assert_eq!(session_search_match_aim(text, "目标", 9), first);
}

#[test]
fn session_search_documents_keep_timeline_jump_identity() {
    let session_id = VibexSessionId::parse("session_search").unwrap();
    let user_item_id = TimelineItemId::new();
    let agent_item_id = TimelineItemId::new();
    let timeline_item = |id: TimelineItemId,
                         sequence: i64,
                         timestamp_ms: i64,
                         source: TimelineSource,
                         payload: TimelinePayload| {
        let kind = payload.kind();
        TimelineItem {
            id,
            session_id: session_id.clone(),
            sequence,
            timestamp_ms,
            source,
            kind,
            correlation_id: None,
            provider_correlation_id: None,
            redaction_state: TimelineRedactionState::None,
            execution_attribution: None,
            payload_depth: vibex_core::TimelinePayloadDepth::Detail,
            payload,
        }
    };
    let documents = session_search_documents(&[
        timeline_item(
            user_item_id.clone(),
            7,
            100,
            TimelineSource::User,
            TimelinePayload::UserMessage(UserMessagePayload {
                text: "查找这段用户内容".into(),
                attachments: Vec::new(),
                ..Default::default()
            }),
        ),
        timeline_item(
            agent_item_id.clone(),
            8,
            120,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "这是对应的回答".into(),
                is_final: true,
            }),
        ),
        timeline_item(
            TimelineItemId::new(),
            9,
            140,
            TimelineSource::Agent,
            TimelinePayload::ToolCall(vibex_core::ToolCallPayload {
                tool_call_id: "call-1".into(),
                tool_name: "job_output".into(),
                status: vibex_core::ToolCallStatus::Completed,
                summary: "job_output 找到了 查找这段用户内容".into(),
                input_summary: None,
                output_summary: None,
                raw_extension: None,
            }),
        ),
    ]);

    // Tool activity is not searchable content: the tool call above repeats
    // the user's query, and it still produces no document to match on.
    assert_eq!(documents.len(), 2);
    assert_eq!(documents[0].item_id.as_deref(), Some(user_item_id.as_str()));
    assert_eq!(documents[0].first_sequence, 7);
    assert_eq!(documents[0].timestamp_ms, 100);
    assert!(documents[0].text.contains("查找这段用户内容"));
    assert_eq!(
        documents[1].item_id.as_deref(),
        Some(agent_item_id.as_str())
    );
    assert_eq!(documents[0].turn_id, documents[1].turn_id);
}

#[test]
fn command_palette_replaces_the_sidebar_search_with_workbench_chrome() {
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("sidebar renderer should remain inspectable");
    assert!(!sidebar.contains("Input::new(&self.session_search)"));
    // The palette searches sessions, settings, and actions, so its entry
    // point sits in the title bar with the other workbench-wide controls
    // rather than inside one project's toolbar.
    assert!(!sidebar.contains("sidebar-search-sessions"));

    let title_bar = source
        .split_once("    fn render_title_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_title_session_menu("))
        .map(|(body, _)| body)
        .expect("title bar should remain inspectable");
    let search = title_bar
        .find("Button::new(\"open-command-palette\")")
        .expect("the palette trigger should be in the title bar");
    let pair_mobile = title_bar
        .find(".id(\"pair-mobile-hover\")")
        .expect("the pair-mobile control should be in the title bar");
    assert!(
        search < pair_mobile,
        "the palette trigger belongs before the pair-mobile control"
    );
    assert!(
        !title_bar.contains(".id(\"runtime-manager-hover\")"),
        "the instance switcher moved from the title bar to the top of the sidebar"
    );
    assert!(title_bar.contains("this.toggle_command_palette(window, cx)"));

    let overlay = source
        .split_once("    fn render_command_palette_overlay(")
        .and_then(|(_, tail)| tail.split_once("\n    fn update_docked_panel_animation("))
        .map(|(body, _)| body)
        .expect("palette overlay should remain inspectable");
    assert!(overlay.contains("self.ensure_global_search_nsh(window, cx)"));
    assert!(overlay.contains(".absolute()"));
    assert!(overlay.contains(".inset_0()"));
    assert!(overlay.contains(".rounded(px(COMMAND_PALETTE_DIALOG_RADIUS))"));
    assert!(!overlay.contains(".border_1()"));
    assert!(!overlay.contains(".border_color("));
    assert!(!overlay.contains("count_label"));
    // Matched rows tint the keyword through their Markdown views, and the
    // find bar's current match is marked active so it paints stronger.
    assert!(source.contains("refresh_markdown_search_highlights"));
    assert!(source.contains("markdown_text_state("));
    assert!(source.contains("markdown_text_view("));

    let snapshot = source
        .split_once("    fn build_global_search_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_global_search_nsh("))
        .map(|(body, _)| body)
        .expect("global search snapshot builder should remain inspectable");
    assert!(snapshot.contains("session_search_match_ranges"));
    assert!(snapshot.contains("settings_section_label"));
    assert!(snapshot.contains("strings.command_palette_hint"));

    let workbench_render = source
        .split_once("impl Render for VibexWorkbench")
        .map(|(_, body)| body)
        .expect("workbench renderer should remain inspectable");
    assert!(workbench_render.contains("clear_session_search_highlight"));

    let load = source
        .split_once("    fn load_agent_session_timeline(")
        .and_then(|(_, tail)| tail.split_once("\n    fn refresh_selected_agent_timeline("))
        .map(|(body, _)| body)
        .expect("timeline loader should remain inspectable");
    let jump = load
        .find("this.apply_pending_session_search_jump(cx)")
        .expect("search jump should run after timeline loading");
    let bottom = load
        .find("this.request_timeline_scroll_to_latest()")
        .expect("normal timeline loading should still follow the bottom");
    assert!(jump < bottom);
}

#[test]
fn token_usage_overview_calculates_context_and_cache_independently() {
    let usage = AgentTokenUsage {
        input_tokens: Some(600),
        cached_read_tokens: Some(1_400),
        context_window_used_tokens: Some(50_000),
        context_window_size_tokens: Some(200_000),
        ..AgentTokenUsage::default()
    };

    assert_eq!(context_window_usage_fraction(&usage), Some(0.25));
    assert_eq!(cache_hit_fraction(&usage), Some(0.7));
    assert_eq!(token_usage_percent(0.256), 26);

    // Codex inclusive input (exact #141 scenario: 126,900 input incl. 126,321 cached,
    // 1,000 output, 127,900 total) must report ~99.54% instead of 49.9%.
    let codex_inclusive = AgentTokenUsage {
        input_tokens: Some(126_900),
        cached_read_tokens: Some(126_321),
        output_tokens: Some(1_000),
        total_tokens: Some(127_900),
        ..AgentTokenUsage::default()
    };
    let codex_fraction = cache_hit_fraction(&codex_inclusive).expect("codex cache fraction");
    assert!((codex_fraction - (126_321.0 / 126_900.0) as f32).abs() < 0.0005);

    // Anthropic exclusive usage with total_tokens stays 70%.
    let claude_exclusive = AgentTokenUsage {
        input_tokens: Some(600),
        cached_read_tokens: Some(1_400),
        cached_write_tokens: Some(250),
        output_tokens: Some(90),
        thought_tokens: Some(30),
        total_tokens: Some(2_370),
        ..AgentTokenUsage::default()
    };
    assert_eq!(cache_hit_fraction(&claude_exclusive), Some(0.7));
}

#[test]
fn token_usage_overview_clamps_overflow_and_handles_missing_data() {
    let overflow = AgentTokenUsage {
        context_window_used_tokens: Some(250_000),
        context_window_size_tokens: Some(200_000),
        ..AgentTokenUsage::default()
    };
    assert_eq!(context_window_usage_fraction(&overflow), Some(1.0));
    assert_eq!(cache_hit_fraction(&overflow), None);

    let empty_cache = AgentTokenUsage {
        input_tokens: Some(0),
        cached_read_tokens: Some(0),
        ..AgentTokenUsage::default()
    };
    assert_eq!(cache_hit_fraction(&empty_cache), Some(0.0));
    assert_eq!(format_compact_tokens(999), "999");
    assert_eq!(format_compact_tokens(12_500), "12.5k");
    assert_eq!(format_compact_tokens(2_000_000), "2.0m");
}

/// The live rate must never widen the status bar as it changes.
#[test]
fn generation_speed_keeps_the_status_bar_a_fixed_width() {
    // Two digits to three is the case the report named.
    for (speed, shown) in [
        (86.0, "86.0 t/s"),
        (412.0, "412.0 t/s"),
        (86.0, "86.0 t/s"),
        (0.0, "0.0 t/s"),
        (7.25, "7.2 t/s"),
    ] {
        assert_eq!(format_generation_speed(speed), shown);
    }
    // Every rate the wide form can print is at most five figures, so the
    // reserved cell covers all of them.
    assert_eq!(format_generation_speed(999.9), "999.9 t/s");
    assert_eq!(format_generation_speed(999.94), "999.9 t/s");
    // The first rate that would print four digits leaves the wide form
    // rather than widening the cell.
    assert_eq!(format_generation_speed(999.95), "1.0k t/s");
    assert_eq!(format_generation_speed(1_240.0), "1.2k t/s");
    assert_eq!(format_generation_speed(12_345.0), "12.3k t/s");
    assert!(
        format_generation_speed(12_345.0).chars().count()
            <= format_generation_speed(999.9).chars().count(),
        "the compact form must fit the cell the wide form already reserved"
    );
    assert_eq!(
        tabular_numerals(),
        FontFeatures::new([(gpui::FontFeatureTag::expect_valid(*b"tnum"), 1)])
    );
}

/// Picking a collaborator with Enter also opens its parameters.
///
/// The chip is the thing the reader just chose, so the runtime controls
/// should already be pointed at it. Leaving the caret after the separator
/// put the chip one keystroke out of reach: the reader had to walk back into
/// it before the controls became the collaborator's.
#[gpui::test]
fn an_accepted_collaborator_lands_the_caret_on_its_chip(cx: &mut TestAppContext) {
    let (input, cx) = composer_token_window("@Co", None, cx);
    let agent_id = AgentId::parse("codex").unwrap();
    let reference = vibex_core::VibexUseRef::runtime_option("option_codex");
    let mut entry = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    entry.id = format!("reference:agent:codex:{}", reference.id);
    entry.label = "@Codex".into();
    entry.insertion_text = "@Codex ".into();
    entry.metadata = vec![
        vibex_core::ProviderBindingMetadata {
            key: vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY.to_string(),
            value: agent_id.as_str().to_string(),
        },
        vibex_core::ProviderBindingMetadata {
            key: vibex_desktop_runtime::COMPOSER_SELECTION_REFERENCE_KEY.to_string(),
            // The metadata carries the full `vibex://` reference, not the id.
            value: reference.as_uri(),
        },
    ];

    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            replace_composer_trigger(input, &entry, 0..3, window, cx);
        });
    });

    let (text, cursor, tokens) = input.read_with(cx, |input, _| {
        (
            input.value().to_string(),
            input.cursor(),
            input.tokens().to_vec(),
        )
    });
    assert_eq!(text, "@Codex ", "the separator is still ordinary text");
    assert_eq!(tokens.len(), 1);
    let chip = tokens[0].range();
    assert_eq!(
        cursor, chip.end,
        "the caret rests on the chip's right edge, not past the separator"
    );
    assert_eq!(
        delegation_edit_subject(&tokens, cursor).and_then(|m| m.agent_id),
        Some(agent_id),
        "one Enter both picks the collaborator and opens its parameters"
    );
}

/// A picked reference is one editing unit.
///
/// The composer keeps the exact text the Agent is sent, the token spans the
/// mention alone — never the separator the entry carries — and one
/// backspace at its end deletes the whole thing instead of one character.
#[gpui::test]
fn an_accepted_reference_becomes_one_atomic_token(cx: &mut TestAppContext) {
    let (input, cx) = composer_token_window("@app", None, cx);
    let mention = "@apps/desktop/src/app.rs";
    let mut entry = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    entry.id = format!("{COMPOSER_FILE_TOKEN_PREFIX}apps/desktop/src/app.rs");
    entry.label = "@app.rs".into();
    entry.insertion_text = format!("{mention} ");
    entry.reference_path = Some("apps/desktop/src/app.rs".into());

    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            replace_composer_trigger(input, &entry, 0..4, window, cx);
        });
    });

    let (text, tokens) = input.read_with(cx, |input, _| {
        (input.value().to_string(), input.tokens().to_vec())
    });
    assert_eq!(
        text,
        format!("{mention} "),
        "the document keeps the text the Agent is sent"
    );
    assert_eq!(tokens.len(), 1, "the mention is one token");
    assert_eq!(tokens[0].range(), 0..mention.len());
    assert_eq!(
        tokens[0].token().label().as_ref(),
        "@app.rs",
        "the chip shows the entry's own name, not the path it was typed as"
    );
    assert_eq!(
        composer_token_reference_path(tokens[0].token().id()),
        Some("apps/desktop/src/app.rs"),
        "a click can find the file from the token alone"
    );

    // The kit lays a token out as the one chip it is, so the composer draws
    // a short name where the document holds a path: the box stays on one
    // line although the path could not.
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let (box_, line_height) = input.read_with(cx, |input, _| {
        (
            input.range_to_bounds(&(0..mention.len())),
            input.line_height().expect("a drawn input has a line"),
        )
    });
    let box_ = box_.expect("the mention should be laid out as a token");
    assert!(
        box_.size.height <= line_height + px(0.5),
        "the chip is one line, not a wrapped path: {box_:?}"
    );

    // The proof that it is atomic: one backspace at the token's end takes
    // the mention and leaves the separator behind.
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.set_selected_range(mention.len()..mention.len(), cx);
            input.focus(window, cx);
        });
        window.dispatch_action(Box::new(InputBackspace), cx);
    });
    assert_eq!(
        input.read_with(cx, |input, _| input.value().to_string()),
        " ",
        "one backspace deletes the whole mention"
    );

    // The same text without the token, for contrast: the chip is what keeps
    // a path this long on one line.
    cx.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value(mention, window, cx));
        let _ = window.draw(cx);
    });
    let plain = input
        .read_with(cx, |input, _| input.range_to_bounds(&(0..mention.len())))
        .expect("the text should be laid out");
    assert!(
        plain.size.height > line_height + px(0.5),
        "the same path as text wraps, so the one-line chip is the token's own box: {plain:?}"
    );
}

/// A collaborator chip leads with the Agent's mark, so the reader can tell
/// who the reference names without reading the label first.
#[gpui::test]
fn an_agent_reference_chip_draws_the_agents_mark(cx: &mut TestAppContext) {
    let (input, cx) = composer_token_window("@Claude", Some("claude Claude Code"), cx);
    let mut entry = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    entry.id = "reference:agent:claude:sha256:test".into();
    entry.label = "@Claude Code".into();
    entry.insertion_text = "@Claude Code ".into();
    entry.metadata = vec![
        vibex_core::ProviderBindingMetadata {
            key: vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY.to_string(),
            value: "claude".into(),
        },
        vibex_core::ProviderBindingMetadata {
            key: vibex_desktop_runtime::COMPOSER_SELECTION_REFERENCE_KEY.to_string(),
            value: vibex_core::VibexUseRef::runtime_option("test").as_uri(),
        },
    ];

    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            replace_composer_trigger(input, &entry, 0..7, window, cx);
        });
        let _ = window.draw(cx);
    });

    assert!(
        cx.debug_bounds("composer-inline-agent-logo").is_some(),
        "the chip should draw the Agent mark before its label"
    );
}

/// Prose is not a reference, so a quick phrase stays ordinary text.
#[gpui::test]
fn a_quick_phrase_inserts_prose_without_a_token(cx: &mut TestAppContext) {
    let (input, cx) = composer_token_window("/rev", None, cx);
    let body = "review the working tree and summarize every risky change";
    let mut entry = command_entry(
        AgentCommandSourceKind::Prompt,
        AgentCommandTrigger::Slash,
        None,
    );
    entry.id = "phrase:review".into();
    entry.label = body.into();
    entry.insertion_text = body.into();

    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            replace_composer_trigger(input, &entry, 0..4, window, cx);
        });
    });

    input.read_with(cx, |input, _| {
        assert_eq!(input.value().as_ref(), body);
        assert!(
            input.tokens().is_empty(),
            "a phrase is prose, and prose is not one editing unit"
        );
        assert_eq!(
            input.selected_range(),
            body.len()..body.len(),
            "the caret lands after the insertion"
        );
    });
}

/// Only an insertion that is a single triggered word is a reference.
#[test]
fn only_a_triggered_single_word_becomes_a_token() {
    let mut command = command_entry(
        AgentCommandSourceKind::Provider,
        AgentCommandTrigger::Slash,
        Some("review"),
    );
    command.insertion_text = "/review ".into();
    assert_eq!(
        composer_token_for_entry(&command).map(|token| token.text().to_string()),
        Some("/review".to_string())
    );

    let mut mention = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    mention.insertion_text = "@src/main.rs ".into();
    assert_eq!(
        composer_token_for_entry(&mention).map(|token| token.text().to_string()),
        Some("@src/main.rs".to_string())
    );

    let mut phrase = command_entry(
        AgentCommandSourceKind::Prompt,
        AgentCommandTrigger::Slash,
        None,
    );
    phrase.insertion_text = "summarize the diff".into();
    assert!(
        composer_token_for_entry(&phrase).is_none(),
        "a phrase would span whitespace and could not be one unit"
    );

    let mut prose = command_entry(
        AgentCommandSourceKind::Provider,
        AgentCommandTrigger::Slash,
        Some("note"),
    );
    prose.insertion_text = "remember this".into();
    assert!(
        composer_token_for_entry(&prose).is_none(),
        "an insertion that carries no trigger is text"
    );
}

/// A token id names its own file, so a click needs nothing else to open it.
#[test]
fn a_file_token_id_names_the_path_it_opens() {
    assert_eq!(
        composer_token_reference_path("reference:file:apps/desktop/src/app.rs"),
        Some("apps/desktop/src/app.rs")
    );
    assert_eq!(
        composer_token_reference_path("provider:acp:runtime:help"),
        None,
        "a command token has nothing to open"
    );
    assert_eq!(composer_token_reference_path("skill:local:user:abc"), None);
}

#[test]
fn an_agent_token_keeps_the_brand_mark_it_was_inserted_with() {
    let agents = vec![("Claude Code".to_string(), "claude Claude Code".to_string())];
    let token = InlineToken::new("reference:agent:claude:sha256:test", "@Claude Code")
        .with_label("@Claude Code");
    assert_eq!(
        composer_token_agent_identity(&token, &agents),
        Some("claude Claude Code".to_string())
    );

    let file = InlineToken::new("reference:file:src/lib.rs", "@src/lib.rs");
    assert_eq!(composer_token_agent_identity(&file, &agents), None);
}

#[test]
fn composer_queue_icons_are_registered_gpui_assets() {
    use gpui::AssetSource as _;

    for path in [
        "icons/vibex/corner-down-right.svg",
        "icons/vibex/pencil.svg",
        "icons/vibex/send.svg",
        "icons/vibex/trash-2.svg",
    ] {
        assert!(
            crate::assets::VibexAssets
                .load(path)
                .expect("composer queue asset lookup should succeed")
                .is_some(),
            "composer queue asset is not registered: {path}"
        );
    }
}

#[gpui::test]
fn composer_queue_visual_contract_draws_at_design_dimensions(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let queue_width = Rc::new(Cell::new(0.0));
    let header_height = Rc::new(Cell::new(0.0));
    let composer_width = Rc::new(Cell::new(0.0));
    let composer_height = Rc::new(Cell::new(0.0));
    let row_height = Rc::new(Cell::new(0.0));
    let queue_bottom = Rc::new(Cell::new(0.0));
    let composer_top = Rc::new(Cell::new(0.0));
    let goal_width = Rc::new(Cell::new(0.0));
    let goal_top = Rc::new(Cell::new(0.0));
    let queue_goal_bottom = Rc::new(Cell::new(0.0));
    let observed_queue_width = queue_width.clone();
    let observed_header_height = header_height.clone();
    let observed_composer_width = composer_width.clone();
    let observed_composer_height = composer_height.clone();
    let observed_row_height = row_height.clone();
    let observed_queue_bottom = queue_bottom.clone();
    let observed_composer_top = composer_top.clone();
    let observed_goal_width = goal_width.clone();
    let observed_goal_top = goal_top.clone();
    let observed_queue_goal_bottom = queue_goal_bottom.clone();
    let (_, cx) = cx.add_window_view(|window, cx| ComposerLayoutProbe {
        input: cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 8)
                .submit_on_enter(true)
                .placeholder("Ask for follow-up changes")
        }),
        queue_width,
        header_height,
        composer_width,
        composer_height,
        row_height,
        queue_bottom,
        composer_top,
        goal_width,
        goal_top,
        queue_goal_bottom,
    });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    // GPUI reports the bordered elements' content boxes. Both surfaces use
    // the same 768px session width contract, with the queue inset by 20px;
    // the two-row InputState raises the composer content box to 116px.
    assert!((observed_queue_width.get() - 726.0).abs() < 0.5);
    assert!(
        (observed_header_height.get() - (COMPOSER_QUEUE_HEADER_HEIGHT - 1.0)).abs() < 0.5,
        "queue header height: {}",
        observed_header_height.get()
    );
    assert!(
        (observed_composer_width.get() - 766.0).abs() < 0.5,
        "composer width: {}",
        observed_composer_width.get()
    );
    assert!(
        (observed_composer_height.get() - 116.0).abs() < 0.5,
        "composer height: {}",
        observed_composer_height.get()
    );
    assert!(
        (observed_row_height.get() - 28.0).abs() < 0.5,
        "row height: {}",
        observed_row_height.get()
    );
    assert!(
        (observed_queue_bottom.get() - observed_composer_top.get()).abs() < 0.5,
        "queue bottom {} should meet composer top {}",
        observed_queue_bottom.get(),
        observed_composer_top.get()
    );
    // The goal row is the queue surface's last row, so it inherits the
    // queue's inset and width instead of forming a second rounded box.
    assert!(
        (observed_goal_width.get() - observed_queue_width.get()).abs() < 0.5,
        "goal row width {} should match the queue surface width {}",
        observed_goal_width.get(),
        observed_queue_width.get()
    );
    // `queue_bottom` is the whole extension stack's bottom edge (it meets
    // the composer top), so the goal row has to sit above it.
    assert!(
        observed_goal_top.get() < observed_queue_bottom.get(),
        "goal row top {} should sit inside the extension stack above {}",
        observed_goal_top.get(),
        observed_queue_bottom.get()
    );
    assert!(
        (observed_queue_goal_bottom.get() - observed_composer_top.get()).abs() < 0.5,
        "the queue surface's goal row should still meet the composer top {}",
        observed_composer_top.get()
    );
}

#[gpui::test]
fn overflowing_composer_stays_anchored_to_the_workbench_bottom(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let input_slot = Rc::new(RefCell::new(None));
    let root_bottom = Rc::new(Cell::new(0.0));
    let shell_bottom = Rc::new(Cell::new(0.0));
    let center_bottom = Rc::new(Cell::new(0.0));
    let workbench_bottom = Rc::new(Cell::new(0.0));
    let composer_bottom = Rc::new(Cell::new(0.0));
    let composer_height = Rc::new(Cell::new(0.0));
    let root_bottom_for_view = root_bottom.clone();
    let shell_bottom_for_view = shell_bottom.clone();
    let center_bottom_for_view = center_bottom.clone();
    let workbench_bottom_for_view = workbench_bottom.clone();
    let composer_bottom_for_view = composer_bottom.clone();
    let composer_height_for_view = composer_height.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8));
        *input_slot.borrow_mut() = Some(input.clone());
        let probe = cx.new(|_| ComposerBottomAnchorProbe {
            input,
            root_bottom: root_bottom_for_view,
            shell_bottom: shell_bottom_for_view,
            center_bottom: center_bottom_for_view,
            workbench_bottom: workbench_bottom_for_view,
            composer_bottom: composer_bottom_for_view,
            composer_height: composer_height_for_view,
        });
        gpui_component::Root::new(probe, window, cx)
    });
    let input = input_slot
        .borrow()
        .clone()
        .expect("composer input should be created with the probe");

    cx.update(|window, cx| {
        let _ = window.draw(cx);
        window.simulate_next_frame(cx);
        let _ = window.draw(cx);
        window.simulate_next_frame(cx);
        let _ = window.draw(cx);
        window.simulate_next_frame(cx);
        let _ = window.draw(cx);
    });
    let initial_root_bottom = root_bottom.get();
    let initial_composer_bottom = composer_bottom.get();
    let initial_composer_height = composer_height.get();

    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            let text = (0..24)
                .map(|line| format!("line {line}"))
                .collect::<Vec<_>>()
                .join("\n");
            input.replace(text, window, cx);
        });
        let _ = window.draw(cx);
        window.simulate_next_frame(cx);
        let _ = window.draw(cx);
        window.simulate_next_frame(cx);
        let _ = window.draw(cx);
    });

    assert!(
        (composer_bottom.get() - root_bottom.get()).abs() < 0.5,
        "root={} shell={} center={} workbench={} composer={} initial_root={} initial_composer={}",
        root_bottom.get(),
        shell_bottom.get(),
        center_bottom.get(),
        workbench_bottom.get(),
        composer_bottom.get(),
        initial_root_bottom,
        initial_composer_bottom
    );
    assert!((composer_bottom.get() - shell_bottom.get()).abs() < 0.5);
    assert!((composer_bottom.get() - center_bottom.get()).abs() < 0.5);
    assert!((composer_bottom.get() - workbench_bottom.get()).abs() < 0.5);
    assert!((initial_composer_bottom - initial_root_bottom).abs() < 0.5);
    assert!(
        composer_height.get() > initial_composer_height + 1.0,
        "multiline input should increase composer height: initial={} current={}",
        initial_composer_height,
        composer_height.get()
    );
}

#[test]
fn slash_command_parser_matches_tauri_token_rules() {
    assert_eq!(
        parse_slash_command_invocation("  /review  src/lib.rs  "),
        Some(("review".into(), Some("src/lib.rs".into())))
    );
    assert_eq!(
        parse_slash_command_invocation("/review\nall files"),
        Some(("review".into(), Some("all files".into())))
    );
    assert!(parse_slash_command_invocation("review").is_none());
    assert!(parse_slash_command_invocation("/").is_none());
    assert!(parse_slash_command_invocation("/review/now").is_none());
}

#[test]
fn composer_suggestion_tabs_clamp_and_pick_their_own_rows() {
    // `/` opens on commands and Right reaches phrases; `@` opens on the
    // workspace files and Right walks to the collaborators, then to the
    // conversations; neither end wraps, so the popup keeps owning the arrow
    // key instead of moving the caret.
    let slash = ComposerSuggestionTab::tabs(Some(AgentCommandTrigger::Slash));
    assert_eq!(
        ComposerSuggestionTab::default(),
        ComposerSuggestionTab::Commands
    );
    assert_eq!(slash.first(), Some(&ComposerSuggestionTab::Commands));
    assert_eq!(
        ComposerSuggestionTab::Commands.moved(slash, false),
        ComposerSuggestionTab::Commands
    );
    assert_eq!(
        ComposerSuggestionTab::Commands.moved(slash, true),
        ComposerSuggestionTab::Phrases
    );
    assert_eq!(
        ComposerSuggestionTab::Phrases.moved(slash, true),
        ComposerSuggestionTab::Phrases
    );
    assert_eq!(
        ComposerSuggestionTab::Phrases.moved(slash, false),
        ComposerSuggestionTab::Commands
    );

    // `@` resolves its own three lists: files, collaborators, then the
    // conversations a task may point at.
    let mention = ComposerSuggestionTab::tabs(Some(AgentCommandTrigger::Mention));
    assert_eq!(
        mention,
        &[
            ComposerSuggestionTab::Files,
            ComposerSuggestionTab::Delegation,
            ComposerSuggestionTab::Sessions
        ]
    );
    assert_eq!(
        ComposerSuggestionTab::Files.moved(mention, false),
        ComposerSuggestionTab::Files
    );
    assert_eq!(
        ComposerSuggestionTab::Files.moved(mention, true),
        ComposerSuggestionTab::Delegation
    );
    assert_eq!(
        ComposerSuggestionTab::Delegation.moved(mention, true),
        ComposerSuggestionTab::Sessions
    );
    assert_eq!(
        ComposerSuggestionTab::Sessions.moved(mention, true),
        ComposerSuggestionTab::Sessions
    );
    // A leftover `/` tab clamps onto the `@` popup's own first tab.
    assert_eq!(
        ComposerSuggestionTab::Phrases.moved(mention, false),
        ComposerSuggestionTab::Files
    );

    // `$` skills and the untriggered list keep one panel of the primary
    // list.
    for trigger in [Some(AgentCommandTrigger::Dollar), None] {
        assert_eq!(
            ComposerSuggestionTab::tabs(trigger),
            &[ComposerSuggestionTab::Commands]
        );
    }

    let mut command = command_entry(
        AgentCommandSourceKind::Provider,
        AgentCommandTrigger::Slash,
        Some("review"),
    );
    command.id = "command:slash".into();
    let mut phrase = command_entry(
        AgentCommandSourceKind::Prompt,
        AgentCommandTrigger::Slash,
        None,
    );
    phrase.id = "phrase:one".into();
    phrase.execution_behavior = AgentCommandExecutionBehavior::None;
    phrase.prompt_id = Some(PromptId::parse("prompt_quick_phrase_test").unwrap());
    let mut file = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    file.id = "reference:file:src/lib.rs".into();
    let mut collaborator = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    collaborator.id = "reference:agent:codex:sha256:test".into();
    let mut conversation = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    conversation.id = "reference:session:session-1".into();
    let commands = vec![command.clone()];
    let phrases = vec![phrase.clone()];
    let files = vec![file.clone()];
    let delegation = vec![collaborator.clone()];
    let sessions = vec![conversation.clone()];
    let rows = |tab: ComposerSuggestionTab| {
        tab.rows(&commands, &phrases, &files, &delegation, &sessions)
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(ComposerSuggestionTab::Commands), vec!["command:slash"]);
    assert_eq!(rows(ComposerSuggestionTab::Phrases), vec!["phrase:one"]);
    assert_eq!(
        rows(ComposerSuggestionTab::Files),
        vec!["reference:file:src/lib.rs"]
    );
    assert_eq!(
        rows(ComposerSuggestionTab::Delegation),
        vec!["reference:agent:codex:sha256:test"]
    );
    assert_eq!(
        rows(ComposerSuggestionTab::Sessions),
        vec!["reference:session:session-1"]
    );
}

#[test]
fn legacy_direct_actions_are_dropped_from_the_collaborator_list() {
    let mut reference = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    reference.id = "reference:agent:codex:sha256:test".into();
    reference.label = "@Codex".into();
    reference.metadata = vec![
        vibex_core::ProviderBindingMetadata {
            key: vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY.to_string(),
            value: "codex".into(),
        },
        vibex_core::ProviderBindingMetadata {
            key: vibex_desktop_runtime::COMPOSER_SELECTION_REFERENCE_KEY.to_string(),
            value: "sha256:test".into(),
        },
    ];
    let mut direct = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    direct.id = "delegate-now:codex:sha256:test".into();
    direct.label = "Delegate now to Codex".into();
    direct.metadata = vec![vibex_core::ProviderBindingMetadata {
        key: vibex_desktop_runtime::COMPOSER_DELEGATE_NOW_KEY.to_string(),
        value: "1".into(),
    }];
    let rows = delegation_suggestions(vec![reference, direct]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "reference:agent:codex:sha256:test");
    assert_eq!(rows[0].label, "@Codex");
    assert_eq!(
        delegation_target(&rows[0]),
        Some(("codex".to_string(), "sha256:test".to_string()))
    );
}

#[test]
fn conversations_keep_their_own_tab_when_the_authority_folds_them_in() {
    let mut collaborator = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    collaborator.id = "reference:agent:codex:sha256:test".into();
    collaborator.label = "@Codex".into();
    collaborator.metadata = vec![
        vibex_core::ProviderBindingMetadata {
            key: vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY.to_string(),
            value: "codex".into(),
        },
        vibex_core::ProviderBindingMetadata {
            key: vibex_desktop_runtime::COMPOSER_SELECTION_REFERENCE_KEY.to_string(),
            value: "sha256:test".into(),
        },
    ];
    let mut conversation = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    conversation.id = "reference:session:session-1".into();
    conversation.label = "@Fix the flaky test".into();
    conversation.metadata = vec![vibex_core::ProviderBindingMetadata {
        key: vibex_desktop_runtime::COMPOSER_SESSION_REFERENCE_KEY.to_string(),
        value: "vibex://session/session-1".into(),
    }];

    // An older paired authority sends the conversations inside the
    // delegation list. They must move to the conversation tab instead of
    // being drawn with a hand-off control they cannot honour, and a row
    // that arrives twice must still be drawn once.
    let (delegation, sessions) = split_mention_suggestions(
        vec![
            collaborator.clone(),
            conversation.clone(),
            conversation.clone(),
        ],
        vec![conversation.clone()],
    );

    assert_eq!(delegation.len(), 1);
    assert_eq!(delegation[0].id, collaborator.id);
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, "reference:session:session-1");
}

#[test]
fn delegation_row_arrows_stop_at_the_two_halves() {
    assert_eq!(
        ComposerDelegationAction::Reference.moved(true),
        Some(ComposerDelegationAction::Delegate)
    );
    assert_eq!(ComposerDelegationAction::Delegate.moved(true), None);
    assert_eq!(
        ComposerDelegationAction::Delegate.moved(false),
        Some(ComposerDelegationAction::Reference)
    );
    assert_eq!(ComposerDelegationAction::Reference.moved(false), None);
}

#[test]
fn composer_suggestion_popup_uses_the_tracked_scroll_region() {
    let source = crate::app::app_source();
    let popup = source
        .split_once("    fn render_composer_suggestions(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Header tab bar of the `/` popup."))
        .map(|(body, _)| body)
        .expect("the suggestion popup should remain inspectable");
    assert!(popup.contains("composer_suggestion_scroll("));
    assert!(!popup.contains(".overflow_y_scrollbar()"));
}

/// A quick phrase is the text it inserts, so the phrase row has to show that
/// text. A free-text name used to claim the whole row, which collapsed the
/// preview to nothing and pushed the source badge out of the popup.
#[gpui::test]
fn quick_phrase_rows_keep_a_long_phrase_inside_the_row(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let body = "开始处理这些问题，不用建任务。完成后我来看即可，不用截图。\
                修改完提交，commit 使用 type(scope): subject 的格式，subject 用英文";
    let mut phrase = command_entry(
        AgentCommandSourceKind::Prompt,
        AgentCommandTrigger::Slash,
        None,
    );
    phrase.id = "phrase:probe".into();
    // A name that is itself a paragraph: the row still owes the preview its
    // own room and the badge its own width.
    phrase.label = format!("{body} 的完整说明与后续步骤都写在名称里");
    phrase.description = Some(body.to_string());
    phrase.insertion_text = body.to_string();
    phrase.execution_behavior = AgentCommandExecutionBehavior::None;

    let (row, name, preview, source) = composer_suggestion_row_bounds(cx, phrase, true, 420.0);

    assert_eq!(
        row.size.height,
        px(COMPOSER_SUGGESTION_MENU_PHRASE_ROW_HEIGHT),
        "a phrase row owns two lines of preview"
    );
    assert!(
        source.right() <= row.right() + px(0.5),
        "source badge {} escaped the row {}",
        source.right(),
        row.right()
    );
    assert!(
        preview.right() <= source.left() + px(0.5),
        "preview {} ran under the source badge {}",
        preview.right(),
        source.left()
    );
    assert!(
        name.right() <= preview.left() + px(0.5),
        "name {} ran under the preview {}",
        name.right(),
        preview.left()
    );
    assert!(
        name.size.width <= row.size.width * COMPOSER_SUGGESTION_NAME_WIDTH_FRACTION + px(1.0),
        "name took {} of a {} row",
        name.size.width,
        row.size.width
    );
    assert!(
        preview.size.width > px(80.0),
        "preview collapsed to {}",
        preview.size.width
    );
}

/// The `/`, `@` and `$` panels share this list, so the wheel must move it
/// and the popup's own handle must follow — that same handle is what
/// keyboard reveal scrolls.
#[gpui::test]
fn composer_suggestion_list_scrolls_and_tracks_its_handle(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let handle = ScrollHandle::new();
    let observed = handle.clone();
    let (_, cx) = cx.add_window_view(|_, _| ComposerSuggestionScrollProbe { handle });

    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    assert!(
        observed.max_offset().y > px(0.0),
        "the list should overflow its viewport: {:?}",
        observed.max_offset()
    );
    let initial_last = cx
        .debug_bounds("suggestion-scroll-last")
        .expect("the last row is laid out")
        .origin
        .y;

    cx.simulate_event(ScrollEvent {
        position: point(px(20.0), px(20.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    assert!(
        observed.offset().y < px(0.0),
        "the wheel should move the tracked handle: {:?}",
        observed.offset()
    );
    let scrolled_last = cx
        .debug_bounds("suggestion-scroll-last")
        .expect("the last row is still laid out")
        .origin
        .y;
    assert!(
        scrolled_last < initial_last,
        "the rows should travel under the viewport: {initial_last:?} -> {scrolled_last:?}"
    );

    let before_reveal = observed.offset().y;
    observed.scroll_to_item(COMPOSER_SUGGESTION_MAX_ROWS - 1);
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    assert!(
        observed.offset().y < before_reveal,
        "keyboard reveal should scroll the same region: {:?} -> {:?}",
        before_reveal,
        observed.offset()
    );
}

#[test]
fn quick_phrases_insert_without_arming_a_slash_command() {
    // A `/name` Prompt runs; a quick phrase is the same source kind but only
    // inserts text, so it must not arm the composer's command invocation.
    let slash_prompt = command_entry(
        AgentCommandSourceKind::Prompt,
        AgentCommandTrigger::Slash,
        Some("review"),
    );
    assert!(is_executable_command_source(&slash_prompt));

    let mut phrase = command_entry(
        AgentCommandSourceKind::Prompt,
        AgentCommandTrigger::Slash,
        None,
    );
    phrase.execution_behavior = AgentCommandExecutionBehavior::None;
    let prompt_id = PromptId::parse("prompt_quick_phrase_test").unwrap();
    phrase.prompt_id = Some(prompt_id.clone());
    assert!(!is_executable_command_source(&phrase));
    assert_eq!(quick_phrase_prompt_id(&phrase), Some(prompt_id));
    assert_eq!(quick_phrase_prompt_id(&slash_prompt), None);

    // Skills and file references share the empty behavior but are not
    // phrases either.
    let mut skill = command_entry(
        AgentCommandSourceKind::Skill,
        AgentCommandTrigger::Dollar,
        None,
    );
    skill.execution_behavior = AgentCommandExecutionBehavior::None;
    assert_eq!(quick_phrase_prompt_id(&skill), None);
}

#[test]
fn suggestion_refresh_keeps_the_same_collection_open() {
    let context = ComposerSuggestionContext {
        target: ComposerTarget::Session,
        request: AgentCommandDiscoverRequest {
            agent_id: None,
            provider_profile_id: None,
            session_id: None,
            workspace_id: None,
            trigger: Some(AgentCommandTrigger::Slash),
            query: Some("r".into()),
            limit: Some(10),
        },
        character_range: 0..2,
    };
    let mut refined = context.clone();
    refined.request.query = Some("re".into());
    refined.character_range = 0..3;
    assert!(composer_suggestion_collection_matches(&context, &refined));

    refined.request.trigger = Some(AgentCommandTrigger::Mention);
    assert!(!composer_suggestion_collection_matches(&context, &refined));
}

#[test]
fn reference_suggestions_show_path_beside_file_name() {
    let mut reference = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    reference.label = "@app.rs".into();
    reference.reference_path = Some("apps/desktop/src/app.rs".into());
    let prompt = command_entry(
        AgentCommandSourceKind::Prompt,
        AgentCommandTrigger::Slash,
        Some("review"),
    );
    assert_eq!(reference.label, "@app.rs");
    assert_eq!(
        composer_suggestion_description(&reference).as_deref(),
        Some("apps/desktop/src/app.rs")
    );
    assert_eq!(
        composer_suggestion_description(&prompt).as_deref(),
        Some("Review changes")
    );
    assert!(
        matches!(composer_suggestion_icon(&reference), IconName::File),
        "a file reference keeps the file icon"
    );
}

/// A collaborator and a conversation arrive as references too, and each row
/// has to say which one it is: the configurations of one Agent differ only
/// in the account and model the row prints beside the name.
#[test]
fn collaborator_and_session_references_print_their_configuration() {
    let mut collaborator = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    collaborator.label = "@Codex".into();
    collaborator.description = Some("Main account · gpt-5".into());
    collaborator.metadata = vec![vibex_core::ProviderBindingMetadata {
        key: vibex_desktop_runtime::COMPOSER_AGENT_REFERENCE_KEY.to_string(),
        value: "codex".into(),
    }];
    assert_eq!(
        composer_suggestion_description(&collaborator).as_deref(),
        Some("Main account · gpt-5")
    );
    // The Agent's own account is the product's, not the owner's, so the row
    // names it the reader's way and keeps the hint behind it.
    collaborator.description = Some("Agent account - you@example.com · gpt-5".into());
    assert_eq!(
        composer_suggestion_description(&collaborator),
        Some(format!(
            "{} - you@example.com · gpt-5",
            locale::text("Agent account", "Agent 账户", "Agent 帳戶")
        ))
    );
    assert!(matches!(
        composer_suggestion_icon(&collaborator),
        IconName::Bot
    ));

    let mut conversation = collaborator.clone();
    conversation.metadata = vec![vibex_core::ProviderBindingMetadata {
        key: vibex_desktop_runtime::COMPOSER_SESSION_REFERENCE_KEY.to_string(),
        value: "vibex://session/session_test".into(),
    }];
    assert!(matches!(
        composer_suggestion_icon(&conversation),
        IconName::Inbox
    ));

    // An empty description is not a row of blank space.
    collaborator.description = Some("   ".into());
    assert_eq!(composer_suggestion_description(&collaborator), None);
}

#[test]
fn preview_terminal_title_matches_tauri() {
    assert_eq!(PREVIEW_TERMINAL_TITLE, "Vibex Shell");
}

#[test]
fn composer_history_walk_is_oldest_sticky_and_ends_on_the_draft() {
    // Entering the walk lands on the newest message and walks backwards.
    assert_eq!(composer_history_previous(None, 3), Some(2));
    assert_eq!(composer_history_previous(Some(2), 3), Some(1));
    assert_eq!(composer_history_previous(Some(1), 3), Some(0));
    // The oldest message is sticky instead of wrapping to the newest, and
    // a session without user messages has nothing to recall.
    assert_eq!(composer_history_previous(Some(0), 3), Some(0));
    assert_eq!(composer_history_previous(None, 0), None);

    // `Down` only walks forward and past the newest message it ends the
    // walk; it never starts one on its own.
    assert_eq!(composer_history_next(Some(0), 3), Some(1));
    assert_eq!(composer_history_next(Some(2), 3), None);
    assert_eq!(composer_history_next(None, 3), None);
}

#[test]
fn composer_history_recall_is_gated_on_an_empty_or_recalled_composer() {
    let source = crate::app::app_source();
    let arrow = source
        .split_once("    fn capture_composer_arrow_action(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Escape on the session composer."))
        .map(|(body, _)| body)
        .expect("composer arrow handling should remain inspectable");
    assert!(arrow.contains("EntityInputHandler::marked_text_range"));
    assert!(arrow.contains("self.composer_suggestions_active(ComposerTarget::Session)"));
    assert!(arrow.contains("self.navigate_composer_history(previous, window, cx)"));
    assert!(arrow.contains("cx.stop_propagation()"));

    let navigate = source
        .split_once("    fn navigate_composer_history(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// End a history recall without sending anything")
        })
        .map(|(body, _)| body)
        .expect("composer history navigation should remain inspectable");
    // Only an empty composer starts a walk, and only `Up` starts it.
    assert!(navigate.contains("if !active && !(previous && empty)"));
    assert!(navigate.contains("composer_history_previous(current, entries.len())"));
    assert!(navigate.contains("composer_history_next(current, entries.len())"));

    // The composer's own change event ends the walk, so typed text is
    // never replaced by a stale draft.
    let subscription = source
        .split_once("fn subscribe_composer_input(")
        .and_then(|(_, tail)| tail.split_once("InputEvent::PressEnter { secondary, shift }"))
        .map(|(body, _)| body)
        .expect("composer input subscription should remain inspectable");
    assert!(subscription.contains("this.reset_composer_history();"));

    // The session composer wires both keys to the shared handler.
    let composer = source
        .split_once(
            "    fn render_composer(\n        &mut self,\n        window: &mut Window,\n        cx: &mut Context<Self>,\n        enabled: bool,\n        pane_focused: bool,\n    ) -> AnyElement {",
        )
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert!(composer.contains("this.capture_composer_arrow_action("));
    assert!(composer.contains("this.capture_composer_escape_action("));
}

#[test]
fn composer_command_detection_requires_a_collapsed_selection() {
    let text = "prefix @src/文件";
    let caret = text.len();
    let trigger = composer_trigger_for_selection(text, caret..caret).unwrap();
    assert_eq!(trigger.query, "src/文件");
    assert!(composer_trigger_for_selection(text, 7..caret).is_none());
}

/// Typing a trigger opens the popup; moving the caret into text that already
/// contains one must not, and Escape has to keep it closed for that token.
#[test]
fn composer_suggestions_open_on_typing_not_on_caret_movement() {
    use ComposerSuggestionRefresh::{Clear, Open, Suppressed};
    let target = ComposerTarget::Session;
    let dismissed = Some(ComposerSuggestionDismissal { target, start: 7 });

    // The token Escape closed stays closed while the caret is inside it,
    // but a different trigger — or a composer that never dismissed one —
    // opens normally.
    assert_eq!(
        ComposerSuggestionRefresh::decide(dismissed, target, Some(7)),
        Suppressed
    );
    assert_eq!(
        ComposerSuggestionRefresh::decide(dismissed, target, Some(0)),
        Open
    );
    assert_eq!(
        ComposerSuggestionRefresh::decide(dismissed, ComposerTarget::NewSession, Some(7)),
        Open
    );
    assert_eq!(
        ComposerSuggestionRefresh::decide(None, target, Some(7)),
        Open
    );
    // Leaving the trigger forgets the dismissal, so retyping opens again.
    assert_eq!(
        ComposerSuggestionRefresh::decide(dismissed, target, None),
        Clear
    );
}

/// Both composers wire typing to the opening refresh and caret movement to
/// the popup-follow refresh, and Escape records the token it closed.
#[test]
fn composer_suggestion_refresh_is_wired_to_text_changes() {
    let source = crate::app::app_source();

    let session_subscription = source
        .split_once("fn subscribe_composer_input(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n/// Field access on the workbench resolves to the borrowed session view.",
            )
        })
        .map(|(body, _)| body)
        .expect("composer input subscription should remain inspectable");
    assert!(
        session_subscription
            .contains("this.refresh_suggestions(ComposerTarget::Session, window, cx);")
    );
    assert!(session_subscription.contains(
        "InputEvent::Focus => this.refresh_active_suggestions(ComposerTarget::Session, cx)"
    ));
    assert!(!session_subscription.contains("InputEvent::Focus => this.refresh_suggestions"));
    assert!(source.contains("this.refresh_active_suggestions(ComposerTarget::NewSession, cx)"));

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert_eq!(
        composer.matches("this.refresh_active_suggestions(").count(),
        2
    );
    assert!(!composer.contains("this.refresh_suggestions("));

    let new_session = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session composer should remain inspectable");
    assert_eq!(
        new_session
            .matches("this.refresh_active_suggestions(")
            .count(),
        2
    );
    assert!(!new_session.contains("this.refresh_suggestions("));

    // Escape remembers the closed token, and every other close forgets it.
    assert!(source.contains("self.suggestion_dismissed = dismissed;"));
    assert!(source.contains("self.suggestion_dismissed = None;"));
}

#[test]
fn selected_slash_entry_controls_command_execution_identity() {
    let prompt = command_entry(
        AgentCommandSourceKind::Prompt,
        AgentCommandTrigger::Slash,
        Some("review"),
    );
    let invocation = resolve_composer_command_invocation("/review staged", Some(&prompt)).unwrap();
    assert_eq!(invocation.command_id.as_deref(), Some("command:test"));
    assert_eq!(invocation.source_kind, AgentCommandSourceKind::Prompt);
    assert_eq!(invocation.arguments.as_deref(), Some("staged"));
    assert!(command_entry_matches_draft("/review staged", Some(&prompt)));
    assert!(!command_entry_matches_draft("/other staged", Some(&prompt)));

    let reference = command_entry(
        AgentCommandSourceKind::Reference,
        AgentCommandTrigger::Mention,
        None,
    );
    assert!(resolve_composer_command_invocation("/review", Some(&reference)).is_none());
}

/// Prose that merely begins with `/` is never executed as a provider slash
/// command: without a menu selection the draft reaches the Agent as a
/// message, so an unrecognized `/name` cannot fail a send.
#[test]
fn typed_slash_text_stays_prose_without_a_menu_selection() {
    assert!(resolve_composer_command_invocation("/status 下方是什么", None).is_none());
    assert!(resolve_composer_command_invocation("/review", None).is_none());
}

#[tokio::test]
async fn new_session_is_announced_before_initial_message_finishes() {
    let (created_tx, mut created_rx) = mpsc::unbounded_channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let submission = tokio::spawn(announce_created_session_before_initial_message(
        created_tx,
        "session-created",
        Some(async move {
            release_rx.await.expect("submission release signal");
            Ok::<_, vibex_core::VibexError>(())
        }),
    ));

    assert_eq!(created_rx.recv().await, Some("session-created"));
    assert!(!submission.is_finished());

    release_tx.send(()).expect("release initial message");
    assert!(submission.await.expect("submission task").is_none());
}

#[test]
fn initial_message_interrupt_is_not_reported_as_a_failure() {
    let interrupted = vibex_core::VibexError::conflict(
        "message_submission_interrupted_before_dispatch",
        "message submission was cancelled before dispatch",
    );
    assert_eq!(initial_message_failure_note(&interrupted), None);

    let failed = vibex_core::VibexError::provider("provider_failed", "provider failed");
    assert_eq!(
        initial_message_failure_note(&failed).as_deref(),
        Some("Session created; initial message failed: provider_failed: provider failed")
    );
}

#[test]
fn fork_session_navigates_after_persistence_before_runtime_completion() {
    let source = crate::app::app_source();
    let fork = source
        .split_once("    fn fork_session_at(")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_inline_user_message_edit("))
        .map(|(body, _)| body)
        .expect("fork session action should remain inspectable");

    let created = fork
        .find("created_rx.recv().await")
        .expect("fork should receive the durable session snapshot");
    let completed = fork
        .find("runner.await")
        .expect("fork should still observe final runtime initialization");

    assert!(fork.contains(".fork_session_with_created_callback("));
    assert!(created < completed);
    assert!(fork.contains("this.select_session_with_history(session_id, false, cx)"));
    assert!(fork.contains("Fork created. Preparing its runtime..."));
    assert!(fork.contains("Forked session is ready"));
}

#[test]
fn persisted_composer_terminal_ids_partition_workspace_terminals() {
    let workspace_id = WorkspaceId::parse("workspace_test").unwrap();
    let terminals = vec![
        terminal_session("terminal_composer", &workspace_id),
        terminal_session("terminal_preview", &workspace_id),
    ];
    let (composer, workbench) =
        partition_terminal_sessions(terminals, &["terminal_composer".to_string()]);

    assert_eq!(
        composer
            .iter()
            .map(|terminal| terminal.id.as_str())
            .collect::<Vec<_>>(),
        ["terminal_composer"]
    );
    assert_eq!(
        workbench
            .iter()
            .map(|terminal| terminal.id.as_str())
            .collect::<Vec<_>>(),
        ["terminal_preview"]
    );
}

#[test]
fn right_panel_resize_grows_leftward_and_stays_bounded() {
    assert_eq!(right_rail_panel_max_width(360), 224.0);
    assert_eq!(right_rail_panel_max_width(1_200), 684.0);
    assert_eq!(right_rail_panel_max_width(1_600), 720.0);
    assert_eq!(docked_right_rail_content_width(336.0), 296.0);
    assert_eq!(
        resized_right_panel_width(360.0, 100.0, 68.0, 224.0, 720.0),
        392.0
    );
    assert_eq!(
        resized_right_panel_width(360.0, 100.0, 900.0, 224.0, 720.0),
        224.0
    );
    assert_eq!(
        resized_right_panel_width(360.0, 100.0, -900.0, 224.0, 720.0),
        720.0
    );
}

#[test]
fn persisted_right_rail_activity_restores_the_system_panel() {
    assert_eq!(
        right_rail_mode_from_activity_id(Some("rail_plugin_system_git")),
        RightRailMode::Git
    );
    assert_eq!(
        right_rail_mode_from_activity_id(Some("rail_plugin_system_files")),
        RightRailMode::Files
    );
    assert_eq!(
        right_rail_activity_id(RightRailMode::Git),
        "rail_plugin_system_git"
    );
    assert_eq!(
        route_right_rail_activity_id("git").as_deref(),
        Some("rail_plugin_system_git")
    );
}

#[test]
fn git_right_rail_entry_is_gated_by_the_selected_session_workspace() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_right_rail_activity_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_management("))
        .map(|(renderer, _)| renderer)
        .expect("right rail activity renderer should remain inspectable");

    assert!(renderer.contains("selected_session_supports_git"));
    assert!(renderer.contains("if git_available"));
    assert!(renderer.contains("RightRailActivity::Git => git_available"));
}

/// The editor button leads the bar and toggles the panel, which shares the
/// right-hand column with this rail.
#[test]
fn right_rail_activity_bar_offers_the_preview_toggle() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_right_rail_activity_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_management("))
        .map(|(renderer, _)| renderer)
        .expect("right rail activity renderer should remain inspectable");

    assert!(renderer.contains("activity-files"));
    assert!(renderer.contains("activity-git"));
    assert!(renderer.contains("activity-preview"));
    assert!(renderer.contains("self.preview_panel_open()"));
    assert!(renderer.contains("this.toggle_preview(cx)"));
    assert!(
        renderer.contains("self.right_rail_activity_order()"),
        "the bar draws its buttons in the reader's order"
    );
}

/// The rail carries panel toggles only: the terminal and the embedded
/// browser are preview surfaces that stay reachable from the editor
/// panel's own tool menus, not from the activity bar.
#[test]
fn the_right_rail_activity_bar_offers_no_terminal_or_browser_entry() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_right_rail_activity_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_management("))
        .map(|(renderer, _)| renderer)
        .expect("right rail activity renderer should remain inspectable");

    assert!(!renderer.contains("activity-terminal"));
    assert!(!renderer.contains("activity-browser"));
    assert!(!renderer.contains("create_preview_terminal"));
    assert!(!renderer.contains("open_browser"));

    let activities = source
        .split_once("enum RightRailActivity {")
        .and_then(|(_, tail)| tail.split_once("\n}"))
        .map(|(activities, _)| activities)
        .expect("the activity list should remain inspectable");
    assert!(!activities.contains("Terminal"));
    assert!(!activities.contains("Browser"));
}

/// The editor button carries the right-hand panel glyph rather than the
/// product mark.
#[test]
fn the_editor_activity_carries_the_right_panel_glyph() {
    let source = crate::app::app_source();
    let icons = source
        .split_once("    fn icon(self) -> Icon {")
        .and_then(|(_, tail)| tail.split_once("\n    }\n}"))
        .map(|(body, _)| body)
        .expect("the activity icons should remain inspectable");

    assert!(icons.contains("icons/vibex/sidebar-right.svg"));
    assert!(!icons.contains("vibex-mark.svg"));
}

/// The two panel toggles carry mirrored glyphs: the sidebar's own on the
/// title bar, the editor's on the right rail.
#[test]
fn the_panel_toggles_carry_their_sidebar_glyphs() {
    let source = crate::app::app_source();
    let title_bar = source
        .split_once("    fn render_title_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_title_session_menu("))
        .map(|(body, _)| body)
        .expect("the title bar should remain inspectable");

    assert!(title_bar.contains("icons/vibex/sidebar-left.svg"));
    assert!(!title_bar.contains("PanelLeftClose"));
}

/// The bar keeps the order the reader dragged it into, and a button the
/// persisted order does not name keeps its built-in place. Ids retired from
/// the bar — the terminal and browser buttons — are simply dropped.
#[test]
fn the_activity_order_follows_the_drag_and_keeps_unknown_buttons() {
    assert_eq!(
        resolved_right_rail_activity_order(&[]),
        vec![
            RightRailActivity::Editor,
            RightRailActivity::Files,
            RightRailActivity::Git,
            RightRailActivity::ChildAgents,
            RightRailActivity::SideChat,
            RightRailActivity::Computer,
            RightRailActivity::Phone,
        ]
    );

    let persisted = vec![
        "rail_activity_browser".to_string(),
        "rail_plugin_system_git".to_string(),
        "rail_plugin_system_git".to_string(),
        "rail_activity_missing".to_string(),
    ];
    assert_eq!(
        resolved_right_rail_activity_order(&persisted),
        vec![
            RightRailActivity::Git,
            RightRailActivity::Editor,
            RightRailActivity::Files,
            RightRailActivity::ChildAgents,
            RightRailActivity::SideChat,
            RightRailActivity::Computer,
            RightRailActivity::Phone,
        ]
    );
}

#[test]
fn dropping_an_activity_moves_it_beside_its_target() {
    let order = resolved_right_rail_activity_order(&[]);

    assert_eq!(
        reordered_right_rail_activities(
            &order,
            RightRailActivity::Editor,
            RightRailActivity::Git,
            RightRailActivityDropPosition::After,
        ),
        vec![
            RightRailActivity::Files,
            RightRailActivity::Git,
            RightRailActivity::Editor,
            RightRailActivity::ChildAgents,
            RightRailActivity::SideChat,
            RightRailActivity::Computer,
            RightRailActivity::Phone,
        ]
    );
    assert_eq!(
        reordered_right_rail_activities(
            &order,
            RightRailActivity::ChildAgents,
            RightRailActivity::Files,
            RightRailActivityDropPosition::Before,
        ),
        vec![
            RightRailActivity::Editor,
            RightRailActivity::ChildAgents,
            RightRailActivity::Files,
            RightRailActivity::Git,
            RightRailActivity::SideChat,
            RightRailActivity::Computer,
            RightRailActivity::Phone,
        ]
    );
    assert_eq!(
        reordered_right_rail_activities(
            &order,
            RightRailActivity::Git,
            RightRailActivity::Git,
            RightRailActivityDropPosition::After,
        ),
        order
    );
}

/// The activity buttons are draggable and the drop target is persisted.
#[test]
fn the_right_rail_activity_bar_reorders_by_drag() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_right_rail_activity_bar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_management("))
        .map(|(renderer, _)| renderer)
        .expect("right rail activity renderer should remain inspectable");

    assert!(renderer.contains("RightRailActivityDrag {"));
    assert!(renderer.contains("DragMoveEvent<RightRailActivityDrag>"));
    assert!(renderer.contains("on_drop("));
    assert!(renderer.contains("right_rail_activity_drop_line(position, cx)"));
    assert!(renderer.contains("this.drop_right_rail_activity("));

    let drop = source
        .split_once("    fn drop_right_rail_activity(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_right_rail_activity_bar("))
        .map(|(body, _)| body)
        .expect("the drop handler should remain inspectable");
    assert!(drop.contains("self.ui_state.right_rail.activity_order = next"));
    assert!(drop.contains("self.queue_ui_state()"));
}

#[test]
fn the_activity_order_interleaves_and_reorders_plugins_with_builtins() {
    let todo = crate::plugin_slots::PluginSlotKey::new(
        vibex_core::PluginId::parse("vibex-ai.todo").unwrap(),
        "todo-panel",
    );
    let focus = crate::plugin_slots::PluginSlotKey::new(
        vibex_core::PluginId::parse("vibex-ai.focus-pomodoro").unwrap(),
        "focus-studio",
    );
    let notion = crate::plugin_slots::PluginSlotKey::new(
        vibex_core::PluginId::parse("vibex-ai.notion-connector").unwrap(),
        "notion-explorer",
    );

    let initial = resolved_right_rail_bar_order(&[], &[todo.clone(), focus.clone()]);
    assert_eq!(
        initial.last(),
        Some(&RightRailBarItem::Plugin(focus.clone()))
    );

    // Dragging a plugin before Files places it between Editor and Files.
    let moved_ids = reordered_right_rail_bar_ids(
        &[],
        &initial,
        &RightRailBarItem::Plugin(focus.clone()),
        &RightRailBarItem::Builtin(RightRailActivity::Files),
        RightRailActivityDropPosition::Before,
    );
    let resolved = resolved_right_rail_bar_order(&moved_ids, &[todo.clone(), focus.clone()]);
    assert_eq!(
        &resolved[..3],
        &[
            RightRailBarItem::Builtin(RightRailActivity::Editor),
            RightRailBarItem::Plugin(focus.clone()),
            RightRailBarItem::Builtin(RightRailActivity::Files),
        ]
    );

    // Switching to a remote authority that only has Notion preserves the
    // saved local `plugin:*` positions when reordering Notion.
    let remote_initial = resolved_right_rail_bar_order(&moved_ids, std::slice::from_ref(&notion));
    let after_remote_drag = reordered_right_rail_bar_ids(
        &moved_ids,
        &remote_initial,
        &RightRailBarItem::Plugin(notion.clone()),
        &RightRailBarItem::Builtin(RightRailActivity::Editor),
        RightRailActivityDropPosition::Before,
    );
    assert!(after_remote_drag.contains(&focus.persisted_id()));
    assert!(after_remote_drag.contains(&todo.persisted_id()));
    assert_eq!(after_remote_drag[0], notion.persisted_id());
}

/// Closing the editor panel collapses it, and the rail's logo button
/// performs the same collapse: the tabs stay open either way.
#[test]
fn closing_the_editor_panel_keeps_its_tabs() {
    let source = crate::app::app_source();
    let collapse = source
        .split_once("    pub(crate) fn collapse_code_preview(")
        .and_then(|(_, tail)| tail.split_once("\n    pub(crate) fn reveal_file_in_right_rail("))
        .map(|(body, _)| body)
        .expect("the collapse path should remain inspectable");

    assert!(collapse.contains("self.close_preview_window(cx)"));
    assert!(collapse.contains("workbench.exit_fullscreen(cx)"));
    assert!(
        !collapse.contains("close_panel_tabs"),
        "collapsing the panel must keep the open tabs"
    );

    let toggle = source
        .split_once("    fn toggle_preview(&mut self, cx: &mut Context<Self>) {")
        .and_then(|(_, tail)| tail.split_once("\n    /// Opens the editor panel"))
        .map(|(body, _)| body)
        .expect("the rail toggle should remain inspectable");
    assert!(
        toggle.contains("self.collapse_code_preview(cx)"),
        "the rail button collapses through the same path"
    );

    // The panel header's close button asks for that same collapse.
    let panel = include_str!("../../code_workbench.rs");
    assert!(panel.contains("\"Close editor\""));
    assert!(panel.contains("parent.collapse_code_preview(cx)"));
}

#[test]
fn git_activity_badge_uses_translucent_success_surface_and_opaque_text() {
    let source = crate::app::app_source();
    let badge = source
        .split_once("fn git_activity_badge(")
        .and_then(|(_, tail)| tail.split_once("fn toggled_sidebar_display"))
        .map(|(body, _)| body)
        .expect("Git activity badge should remain inspectable");

    assert!(badge.contains(".bg(cx.theme().success.opacity(0.10))"));
    assert!(badge.contains(".text_color(cx.theme().success)"));
}

#[test]
fn sidebar_toggle_pins_inline_or_drawer_without_persisting_hover_preview() {
    assert_eq!(
        toggled_sidebar_display(true, false, false),
        SidebarDisplayState {
            requested_open: true,
            drawer_open: false,
        }
    );
    assert_eq!(
        toggled_sidebar_display(true, true, false),
        SidebarDisplayState {
            requested_open: false,
            drawer_open: false,
        }
    );
    assert_eq!(
        toggled_sidebar_display(false, false, false),
        SidebarDisplayState {
            requested_open: true,
            drawer_open: true,
        }
    );
    assert_eq!(
        toggled_sidebar_display(false, true, true),
        SidebarDisplayState {
            requested_open: true,
            drawer_open: false,
        }
    );
}

#[test]
fn sidebar_navigation_closes_floating_mode_without_pinning_hover_preview() {
    assert_eq!(
        sidebar_display_after_navigation(true, true),
        SidebarDisplayState {
            requested_open: false,
            drawer_open: false,
        }
    );
    assert_eq!(
        sidebar_display_after_navigation(false, true),
        SidebarDisplayState {
            requested_open: false,
            drawer_open: false,
        }
    );
    assert_eq!(
        sidebar_display_after_navigation(true, false),
        SidebarDisplayState {
            requested_open: true,
            drawer_open: false,
        }
    );

    let source = crate::app::app_source();
    let dismissal = source
        .split_once("    fn dismiss_sidebar_for_navigation(")
        .and_then(|(_, tail)| tail.split_once("\n    fn suppress_sidebar_hover_preview("))
        .map(|(body, _)| body)
        .expect("sidebar navigation dismissal should remain inspectable");
    assert!(dismissal.contains("if hover_preview_was_open"));
    assert!(dismissal.contains("self.suppress_sidebar_hover_preview();"));
}

#[test]
fn sidebar_popup_menus_latch_the_hover_preview_open() {
    let source = crate::app::app_source();
    let schedule = source
        .split_once("    fn schedule_sidebar_hover_preview_close(")
        .and_then(|(_, tail)| tail.split_once("\n    fn handle_sidebar_hover("))
        .map(|(body, _)| body)
        .expect("hover preview close scheduler should remain inspectable");
    assert!(schedule.contains("self.sidebar_menu_hover_latch"));

    let latch = source
        .split_once("    fn begin_sidebar_menu_hover(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_sidebar("))
        .map(|(body, _)| body)
        .expect("sidebar menu latch should remain inspectable");
    assert!(latch.contains("self.sidebar_menu_hover_latch = true;"));
    assert!(latch.contains("fn hold_sidebar_hover_preview_for_menu("));
    assert!(latch.contains("DismissEvent"));
    assert!(latch.contains("schedule_sidebar_hover_preview_close"));

    // Every sidebar popup menu builder must arm the latch so the hover
    // preview survives the pointer moving onto the occluding menu.
    for builder in [
        "    fn build_title_session_menu(",
        "    fn build_sidebar_toolbar_more_menu(",
        "    fn build_sidebar_root_menu(",
        "    fn build_sidebar_project_menu(",
        "    fn build_sidebar_workspace_menu(",
        "    fn build_sidebar_folder_menu(",
    ] {
        let body = source
            .split_once(builder)
            .and_then(|(_, tail)| tail.split_once("\n    fn "))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{builder} should remain inspectable"));
        assert!(
            body.contains("begin_sidebar_menu_hover"),
            "{builder} should latch the hover preview"
        );
    }

    // The session-row context menu is built inline and must latch too.
    let session_menu = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_panel("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    assert!(session_menu.contains("begin_sidebar_menu_hover"));
}

#[test]
fn sidebar_session_navigation_leaves_management_without_background_navigation() {
    let source = crate::app::app_source();
    let selection = source
        .split_once("    fn select_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn select_session_with_history("))
        .map(|(body, _)| body)
        .expect("sidebar session navigation should remain inspectable");
    let management_route = selection
        .find("self.sync_current_navigation_entry();")
        .expect("session navigation should preserve the management route");
    let agent_route = selection
        .find("self.ui_state.workbench.active_tab = \"agent\".to_string();")
        .expect("session navigation should restore the agent workbench");
    let session_load = selection
        .find("self.select_session_with_history(session_id.clone(), !primary_tab_changed, cx);")
        .expect("session navigation should load the selected session");
    let history_push = selection
        .find("self.push_current_navigation_entry();")
        .expect("session navigation should add the agent route to history");
    assert!(management_route < agent_route);
    assert!(agent_route < session_load);
    assert!(session_load < history_push);

    let events = source
        .split_once("    fn apply_desktop_event(")
        .and_then(|(_, tail)| tail.split_once("\n    fn rebuild_timeline_sizes("))
        .map(|(body, _)| body)
        .expect("desktop event refreshes should remain inspectable");
    assert!(!events.contains("select_session"));
    // Runtime-selection events are scoped by their required session id;
    // only an actual timeline recovery path refreshes the selected session.
    assert_eq!(
        events
            .matches("self.refresh_selected_agent_timeline(cx);")
            .count(),
        1
    );
}

#[test]
fn usage_navigation_is_independent_and_sits_above_projects() {
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("sidebar renderer should remain inspectable");
    let config = sidebar
        .find("Button::new(\"sidebar-config-center\")")
        .expect("Config Center entry should exist");
    let usage = sidebar
        .find("Button::new(\"sidebar-usage-statistics\")")
        .expect("Usage Statistics entry should exist");
    let projects = sidebar
        .find("strings.sidebar_projects")
        .expect("Projects section should exist");
    assert!(config < usage);
    assert!(usage < projects);
    assert!(sidebar.contains(".selected(usage_selected)"));

    let route = source
        .split_once("    fn apply_workbench_route(")
        .and_then(|(_, tail)| tail.split_once("\n    fn navigate_back("))
        .map(|(body, _)| body)
        .expect("route application should remain inspectable");
    assert!(route.contains("\"usage\" => \"usage\".to_string()"));
    assert!(route.contains("usage.activate(session_filter, cx)"));

    // The live indicator rides the footer now, so the opener lives there.
    let composer = source
        .split_once("    fn render_composer_footer(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Renders the composer of the borrowed view.")
        })
        .map(|(body, _)| body)
        .expect("composer footer should remain inspectable");
    assert!(composer.contains("Button::new(\"open-session-usage\")"));
    assert!(composer.contains("this.open_usage(Some(usage_session_id.clone()), cx);"));
}

#[test]
fn composer_trailing_controls_stack_above_the_control_row() {
    let source = crate::app::app_source();
    let composer = source
        .split_once(
            "    fn render_composer(\n        &mut self,\n        window: &mut Window,\n        cx: &mut Context<Self>,\n        enabled: bool,\n        pane_focused: bool,\n    ) -> AnyElement {",
        )
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    let fullscreen = composer
        .rfind("Button::new(\"toggle-composer-expanded\")")
        .expect("composer fullscreen action should exist");
    let control_row = composer
        .find("id(\"composer-runtime-controls-left\")")
        .expect("the full box's control row should exist");
    let primary_action = composer
        .rfind(".children(primary_action.take())")
        .expect("send or stop action should exist");
    // The corner carries the expand toggle only, above the control row:
    // the clock, the terminal and the usage ring moved to the footer.
    assert!(fullscreen < control_row);
    assert!(control_row < primary_action);
    assert!(!composer.contains("render_composer_terminal_menu("));
    assert!(!composer.contains("render_message_schedule_button_sized("));
    assert!(!composer.contains("open-session-usage"));
    let footer = source
        .split_once("    fn render_composer_footer(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Renders the composer of the borrowed view.")
        })
        .map(|(body, _)| body)
        .expect("composer footer should remain inspectable");
    let clock = footer
        .find("render_message_schedule_button_sized(")
        .expect("the footer should carry the message schedule");
    let terminal = footer
        .find("render_composer_terminal_menu(")
        .expect("the footer should carry the terminal toggle");
    let usage = footer
        .find("Button::new(\"open-session-usage\")")
        .expect("the footer should carry the usage ring");
    assert!(clock < terminal);
    assert!(terminal < usage);
}

#[test]
fn composer_terminal_close_action_lives_in_each_tab() {
    let source = crate::app::app_source();
    let tab = source
        .split_once("    fn render_composer_terminal_tab(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_terminal("))
        .map(|(body, _)| body)
        .expect("composer terminal tab renderer should remain inspectable");
    let terminal = source
        .split_once("    fn render_composer_terminal(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_inline_composer_attachments("))
        .map(|(body, _)| body)
        .expect("composer terminal renderer should remain inspectable");

    assert!(tab.contains("close-composer-terminal:"));
    assert!(tab.contains(".aria_selected(active)"));
    // The selected tab is named to the bar, which paints the folder shape;
    // the tab itself no longer draws an underline of its own.
    assert!(tab.contains(".selected(active)"));
    assert!(!terminal.contains("Button::new(\"kill-composer-terminal\")"));
}

/// The footer's three marks draw at one optical size inside one seat.
///
/// The kit pads a sized button that carries children by a fifth of its side
/// and clips what escapes, so a 14px glyph in a 22px seat lost a hair of its
/// own stroke on all four edges — the clock's ring and the terminal's frame
/// read as cut. The usage ring failed the other way: `ProgressCircle` paints
/// at three quarters of the square it is given, so the seat's own 22px
/// landed a 16.5px disc beside two 14px glyphs. Both halves are measured
/// here, with the edge the caret lights, so the row cannot drift back into
/// either mistake.
#[test]
fn composer_footer_marks_share_one_seat_and_one_optical_size() {
    let source = crate::app::app_source();
    assert_eq!(COMPOSER_FOOTER_GLYPH_SIZE - COMPOSER_FOOTER_RING_SIZE, 1.0);
    const { assert!(COMPOSER_FOOTER_RING_SIZE < COMPOSER_FOOTER_CONTROL_SIZE) };
    assert_eq!(PROGRESS_CIRCLE_DRAWN_SCALE, 0.75);
    const { assert!(COMPOSER_FOCUSED_INPUT_RING_MIX > 0.5) };
    const { assert!(COMPOSER_FOCUSED_INPUT_RING_MIX < 1.0) };

    let footer = source
        .split_once("    fn render_composer_footer(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Renders the composer of the borrowed view.")
        })
        .map(|(body, _)| body)
        .expect("composer footer should remain inspectable");
    let usage = footer
        .split_once("Button::new(\"open-session-usage\")")
        .and_then(|(_, tail)| tail.split_once(".on_click"))
        .map(|(body, _)| body)
        .expect("the usage ring's button should remain inspectable");
    assert!(usage.contains(".size(px(COMPOSER_FOOTER_CONTROL_SIZE))"));
    assert!(
        usage.contains(".p(px(0.0))"),
        "the ring's seat must not inset the readout it carries"
    );

    let terminal = source
        .split_once("    fn render_composer_terminal_menu(")
        .and_then(|(_, tail)| tail.split_once(".child(composer_instrument_glyph("))
        .map(|(body, _)| body)
        .expect("the terminal control should remain inspectable");
    assert!(terminal.contains(".size(px(size))"));
    assert!(
        terminal.contains(".p(px(0.0))"),
        "the terminal's glyph owns its whole seat"
    );
    assert!(
        terminal.contains("composer_instrument_hover_target("),
        "the terminal's mark fades under a wrapper, not under its tooltip's button"
    );
    assert!(
        terminal.contains("COMPOSER_TERMINAL_HOVER_KEY"),
        "and answers the pointer under the footer's own key"
    );
    assert!(
        terminal.contains("COMPOSER_FOOTER_INSTRUMENT_REST_INK"),
        "and rests at the footer's ink rather than the caption's"
    );

    let schedule = include_str!("../../message_schedule.rs");
    let sized = schedule
        .split_once("    fn render_message_schedule_button_at(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The element id the popover"))
        .map(|(body, _)| body)
        .expect("the sized schedule control should remain inspectable");
    assert!(
        sized.contains(".p(px(0.0))"),
        "the clock's glyph owns its whole seat"
    );
    assert!(
        sized.contains("composer_instrument_hover_target("),
        "the clock answers the pointer under a wrapper around its trigger"
    );
    assert!(
        sized.contains("composer_instrument_glyph("),
        "the clock draws the footer's two inks"
    );
    assert!(
        sized.contains("COMPOSER_FOOTER_INSTRUMENT_REST_INK"),
        "the clock rests at the footer's ink like the terminal beside it"
    );

    let ring = source
        .split_once("fn render_cache_token_ring(")
        .and_then(|(_, tail)| tail.split_once(".value(context_percent)"))
        .map(|(body, _)| body)
        .expect("the usage ring should remain inspectable");
    assert!(
        ring.contains(".size(px(COMPOSER_FOOTER_RING_SIZE / PROGRESS_CIRCLE_DRAWN_SCALE))"),
        "the readout is asked for its drawn diameter, not for the seat's square"
    );
}

/// The surface's attach and expand controls answer the pointer too.
///
/// A draft's most frequent controls must say they are pressable the same way
/// the footer's instruments do: a step darker at rest, the foreground's ink
/// under the pointer. Both densities share one fade key per control, so a
/// draft that flips density under the pointer keeps the highlight instead of
/// losing it with the rebuilt button, and the trailing corner draws its own
/// glyph so it can carry that ink at all — the kit's `.icon(...)` tints with
/// the button's foreground, which a ghost button never changes.
#[test]
fn composer_surface_controls_answer_the_pointer_with_one_ink() {
    let source = crate::app::app_source();
    const { assert!(COMPOSER_ROW_INSTRUMENT_REST_INK < COMPOSER_INSTRUMENT_HOVER_INK) };
    const { assert!(COMPOSER_ROW_INSTRUMENT_REST_INK > COMPOSER_FOOTER_INSTRUMENT_REST_INK) };
    assert_eq!(
        COMPOSER_SURFACE_GLYPH_SIZE * 2.0,
        COMPOSER_SLIM_ROW_CONTROL_SIZE
    );

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    // Each control draws itself once per density: one key read for the ink
    // plus one wrapper per button that listens under it.
    assert_eq!(
        composer.matches("COMPOSER_ATTACH_HOVER_KEY").count(),
        3,
        "both attach buttons listen under the one attach key"
    );
    assert_eq!(
        composer.matches("COMPOSER_EXPAND_HOVER_KEY").count(),
        3,
        "both expand buttons listen under the one expand key"
    );
    assert_eq!(
        composer.matches("composer_instrument_glyph(").count(),
        4,
        "both densities draw attach and expand as tinted children"
    );
    assert_eq!(
        composer
            .matches("composer_instrument_hover_target(")
            .count(),
        4,
        "every one of those buttons fades under a wrapper, never on the button itself"
    );
    assert!(
        composer.contains(".p(px(0.0))"),
        "the corner's glyph needs the whole seat once it stops being a kit icon"
    );
    assert!(
        composer.contains("COMPOSER_SURFACE_GLYPH_SIZE"),
        "the corner draws the slim row's mark, so one control is one size"
    );
    assert!(
        !composer.contains(".icon(if self.composer_expanded {"),
        "the corner must draw its own glyph to carry the fade's ink"
    );
    assert!(
        !composer.contains("motion::hover_listener("),
        "every one of these buttons carries a tooltip, which owns its one hover listener"
    );
}

/// The wrapper really is what receives the pointer.
///
/// The kit's tooltip owns each instrument button's one `on_hover`, so the
/// fade hangs on a div drawn around the seat. A source inspection can only
/// see the call; this drives a real pointer across the seat and reads the
/// fade store back, because a mark that never lights is exactly the bug a
/// hover implementation can hide from its own tests.
#[gpui::test]
fn composer_instrument_hover_wrapper_lifts_the_marks_ink(cx: &mut TestAppContext) {
    struct Probe;

    impl Render for Probe {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let ink = composer_instrument_ink(
                motion::hover_t(COMPOSER_TERMINAL_HOVER_KEY),
                COMPOSER_FOOTER_INSTRUMENT_REST_INK,
                cx,
            );
            div()
                .debug_selector(|| "composer-instrument-probe".to_string())
                .w(px(COMPOSER_FOOTER_CONTROL_SIZE))
                .h(px(COMPOSER_FOOTER_CONTROL_SIZE))
                .child(composer_instrument_hover_target(
                    COMPOSER_TERMINAL_HOVER_KEY,
                    cx.entity_id(),
                    Button::new("composer-instrument-probe-button")
                        .ghost()
                        .compact()
                        .size(px(COMPOSER_FOOTER_CONTROL_SIZE))
                        .p(px(0.0))
                        .tooltip("probe")
                        .child(composer_instrument_glyph(
                            Icon::new(IconName::SquareTerminal),
                            COMPOSER_FOOTER_GLYPH_SIZE,
                            ink,
                        )),
                ))
                .into_any_element()
        }
    }

    cx.update(gpui_component::init);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let probe = cx.new(|_| Probe);
        gpui_component::Root::new(probe, window, cx)
    });
    // Paint once so the wrapper's hitbox exists, then find the seat.
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let seat = cx
        .debug_bounds("composer-instrument-probe")
        .expect("the probe should be painted");
    let seat_limit = px(COMPOSER_FOOTER_CONTROL_SIZE + 1.0);
    assert!(
        seat.size.width <= seat_limit && seat.size.height <= seat_limit,
        "the fade must hug the seat, not the whole page: {seat:?}"
    );

    // Park the pointer clear of the seat, then walk it onto the seat. The
    // enter is the half that matters: a wrapper that never hears the pointer
    // is the bug this test exists to catch.
    cx.update(|window, cx| {
        window.simulate_mouse_move(seat.bottom_right() + point(px(120.0), px(120.0)), cx);
        let _ = window.draw(cx);
    });
    std::thread::sleep(std::time::Duration::from_millis(220));
    let parked = motion::hover_t(COMPOSER_TERMINAL_HOVER_KEY);
    assert!(
        parked < 0.05,
        "a pointer clear of the seat leaves the mark at rest: {parked}"
    );

    cx.update(|window, cx| {
        window.simulate_mouse_move(seat.center(), cx);
        let _ = window.draw(cx);
    });
    std::thread::sleep(std::time::Duration::from_millis(60));
    let hovered = motion::hover_t(COMPOSER_TERMINAL_HOVER_KEY);
    assert!(
        hovered > 0.05,
        "the wrapper's enter has to reach the fade store: {hovered}"
    );

    cx.update(|window, cx| {
        window.simulate_mouse_move(seat.bottom_right() + point(px(120.0), px(120.0)), cx);
        let _ = window.draw(cx);
    });
    std::thread::sleep(std::time::Duration::from_millis(220));
    let left = motion::hover_t(COMPOSER_TERMINAL_HOVER_KEY);
    assert!(
        left < 0.05,
        "and the leave has to fade the mark back to rest: {left}"
    );
}

/// A caret in the box lights its edge; the pane flag still outranks it.
#[test]
fn composer_surface_border_answers_for_both_rings() {
    let source = crate::app::app_source();
    let border = source
        .split_once("fn composer_surface_border(")
        .and_then(|(_, tail)| tail.split_once("\n}\n"))
        .map(|(body, _)| body)
        .expect("the composer's edge should remain inspectable");
    assert!(
        border.contains("if pane_focused {"),
        "a focused pane takes the ring outright"
    );
    assert!(
        border.contains("motion::mix(rest, cx.theme().ring, COMPOSER_FOCUSED_INPUT_RING_MIX)"),
        "the caret's highlight is a blend, not a second focus ring"
    );

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert!(
        composer.contains(".is_focused(window)"),
        "the edge reads the caret the box actually holds"
    );
    assert!(composer.contains("composer_input_focused,"));

    let subscription = source
        .split_once("fn subscribe_composer_input(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n/// Field access on the workbench resolves to the borrowed session view.",
            )
        })
        .map(|(body, _)| body)
        .expect("composer input subscription should remain inspectable");
    assert!(
        subscription.contains("matches!(event, InputEvent::Focus | InputEvent::Blur)"),
        "focus and blur ask for the frame that draws the edge"
    );
}

/// A glide repaints the composer alone, and its measurements wait.
#[test]
fn composer_height_glide_repaints_only_its_host_view() {
    let source = crate::app::app_source();
    let composer_view = source
        .split_once("impl Render for ComposerView {")
        .and_then(|(_, tail)| tail.split_once("\n/// The transcript's own render boundary."))
        .map(|(body, _)| body)
        .expect("the composer's host view should remain inspectable");
    assert!(composer_view.contains("motion::with_height_owner(owner,"));
    assert!(
        composer_view.contains("motion::schedule_height_morph_frames(window);"),
        "the host ticks the store after the render that may have armed a glide"
    );

    let measure = source
        .split_once("fn composer_measurement_wants_repaint(")
        .and_then(|(_, tail)| tail.split_once("\n}\n"))
        .map(|(body, _)| body)
        .expect("the measurement gate should remain inspectable");
    assert!(measure.contains("motion::height_morph_in_flight(morph_key)"));

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert_eq!(
        composer
            .matches("composer_measurement_wants_repaint(")
            .count(),
        2,
        "both measurements — the surface and the input slot — wait out a glide"
    );
    assert_eq!(
        composer.matches("composer_surface_morph_key(").count(),
        1,
        "one spelling of the morph key keeps render and measurement in step"
    );
}

#[test]
fn composer_terminal_fullscreen_expands_like_input_composer() {
    let source = crate::app::app_source();
    let terminal = source
        .split_once("    fn render_composer_terminal(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_inline_composer_attachments("))
        .map(|(body, _)| body)
        .expect("composer terminal renderer should remain inspectable");
    assert!(terminal.contains("this.flex_1().min_h_0().pt_4()"));
    assert!(terminal.contains("when_some(resize_handle"));
    assert!(terminal.contains("composer-terminal-resize-handle"));
    assert!(terminal.contains("ComposerTerminalResizeDrag"));
    // Both hosts draw the one card, so the panel cannot drift away from
    // what the Composer mode renders.
    assert!(terminal.contains("ComposerTerminalChrome::Composer"));
    assert!(terminal.contains("ComposerTerminalChrome::Panel"));

    let workbench = source
        .split_once("    fn render_agent_workbench(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    assert!(workbench.contains("let composer_fullscreen = if self.composer_terminal_mode {"));
    assert!(workbench.contains(".when(!composer_fullscreen, |this| this.flex_1())"));
    assert!(workbench.contains(".when(composer_fullscreen, |this| this.h_0().flex_none())"));

    let resize = source
        .split_once("    fn update_composer_terminal_resize(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_composer_terminal_resize("))
        .map(|(body, _)| body)
        .expect("terminal resize updater should remain inspectable");
    assert!(resize.contains("drag.start_height - (window_y - drag.start_window_y)"));
}

#[test]
fn composer_terminal_panel_hosts_the_same_card_and_lifts_the_input() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_composer_terminal_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_terminal_card("))
        .map(|(body, _)| body)
        .expect("composer terminal panel renderer should remain inspectable");
    assert!(panel.contains("composer_terminal_panel_mounted"));
    assert!(panel.contains("COMPOSER_TERMINAL_PANEL_TRANSITION_DURATION"));
    assert!(panel.contains("\"composer-terminal-panel-open\""));
    assert!(panel.contains("\"composer-terminal-panel-close\""));
    // The panel pulls the full width the Composer works in rather than
    // matching the input's content column, and it is one surface for the
    // whole workbench instead of one per conversation pane.
    assert!(panel.contains(".w_full()"));
    assert!(!panel.contains("content_max_width"));
    // The animated panel height must not become the terminal's layout
    // height: a shrinking box used to resize the PTY to one row while the
    // panel closed. The fixed-height terminal box keeps its own size.
    let terminal_box = panel
        .split_once(".h(px(terminal_height))")
        .expect("the panel should size its terminal box")
        .1;
    assert!(
        terminal_box
            .split_once(".child(card)")
            .is_some_and(|(box_style, _)| box_style.contains(".flex_none()")),
        "the terminal box must not shrink inside the panel transition"
    );

    let shell = source
        .split_once("    fn render_shell(")
        .and_then(|(_, tail)| tail.split_once("\nfn preview_panel_placement("))
        .map(|(body, _)| body)
        .expect("shell should remain inspectable");
    assert!(shell.contains("let terminal_panel = (agent_open && !new_session_open)"));
    assert!(shell.contains(".when_some(terminal_panel, |this, panel| this.child(panel))"));
    // The columns sit above the panel inside the sidebar's sibling, which
    // is what lifts the rail and not just the conversation.
    assert!(shell.contains(".child(workbench)\n                    .when_some(terminal_panel"));
    let page = source
        .split_once("    fn render_agent_workbench_for(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_pane_rail("))
        .map(|(body, _)| body)
        .expect("the session page should remain inspectable");
    assert!(!page.contains("render_composer_terminal_panel"));

    let toggle = source
        .split_once("    fn toggle_composer_terminal(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_code_file("))
        .map(|(body, _)| body)
        .expect("composer terminal toggle should remain inspectable");
    assert!(toggle.contains("self.composer_terminal_panel_open"));
    assert!(toggle.contains("self.set_composer_terminal_panel_open(false, cx)"));
    assert!(toggle.contains("self.switch_to_composer_terminal("));

    // The last terminal leaving the panel is the other way it collapses.
    let close = source
        .split_once("    fn kill_composer_terminals(")
        .and_then(|(_, tail)| tail.split_once("\n    fn switch_composer_terminal_shell("))
        .map(|(body, _)| body)
        .expect("composer terminal close should remain inspectable");
    assert!(close.contains("this.set_composer_terminal_panel_open(false, cx)"));

    let tools_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_tools.rs");
    let settings = tools_ui
        .split_once("pub fn render_terminal_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_browser_page("))
        .map(|(body, _)| body)
        .expect("NSH terminal settings page should remain inspectable");
    assert!(settings.contains("SettingsCommand::SetTerminalOpenMode("));
    assert!(settings.contains("TerminalOpenMode::BottomPanel"));
    assert!(settings.contains("TerminalOpenMode::Composer"));

    // Panel mode is the default the preference ships with, so a fresh
    // install presses the terminal button into the panel.
    assert_eq!(TerminalOpenMode::default(), TerminalOpenMode::BottomPanel);
}

#[test]
fn sidebar_project_highlight_yields_to_the_selected_session() {
    assert!(sidebar_project_is_active(
        Some("workspace_a"),
        "workspace_a",
        false
    ));
    assert!(!sidebar_project_is_active(
        Some("workspace_a"),
        "workspace_a",
        true
    ));
    assert!(!sidebar_project_is_active(
        Some("workspace_b"),
        "workspace_a",
        false
    ));
}

#[test]
fn selected_session_background_increases_contrast_in_both_themes() {
    let light_accent = theme::semantic_color("sidebar-accent", false);
    let light_selected = sidebar_selected_session_background(light_accent, false);
    assert!(light_selected.l < light_accent.l);

    let dark_accent = theme::semantic_color("sidebar-accent", true);
    let dark_selected = sidebar_selected_session_background(dark_accent, true);
    assert!(dark_selected.l > dark_accent.l);
}

/// The unselected title sits one step below the selected row, but it still
/// carries the row's name, so it has to clear the WCAG contrast floor on
/// the sidebar surface in both appearances.
#[test]
fn unselected_session_titles_clear_the_contrast_floor() {
    fn linear(value: f32) -> f32 {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    }
    fn luminance(rgb: Rgba) -> f32 {
        0.2126 * linear(rgb.r) + 0.7152 * linear(rgb.g) + 0.0722 * linear(rgb.b)
    }
    /// GPUI converts to linear before blending, so the alpha title
    /// composites against the surface per channel before the ratio.
    fn ratio(title: Hsla, surface: Hsla) -> f32 {
        let title = title.to_rgb();
        let surface = surface.to_rgb();
        let alpha = title.a;
        let mixed = |title_channel: f32, surface_channel: f32| {
            linear(title_channel) * alpha + linear(surface_channel) * (1.0 - alpha)
        };
        let foreground = 0.2126 * mixed(title.r, surface.r)
            + 0.7152 * mixed(title.g, surface.g)
            + 0.0722 * mixed(title.b, surface.b);
        let background = luminance(surface);
        (background.max(foreground) + 0.05) / (background.min(foreground) + 0.05)
    }

    for dark in [false, true] {
        let surface = theme::semantic_color("sidebar", dark);
        let title = sidebar_unselected_session_foreground(
            theme::semantic_color("sidebar-foreground", dark),
            dark,
        );
        let actual = ratio(title, surface);
        assert!(
            actual >= 4.5,
            "the {} unselected session title is {actual:.2}:1",
            if dark { "dark" } else { "light" }
        );
        // The selected row keeps the strongest treatment, and light mode
        // must never fall back to the quiet wash dark mode keeps.
        assert!(title.a < 1.0);
        assert_eq!(title.a, if dark { 0.72 } else { 0.88 });
    }
}

#[test]
fn workspace_focus_border_increases_contrast_in_both_themes() {
    let light_accent = theme::semantic_color("sidebar-accent", false);
    let light_border = sidebar_workspace_focus_border(light_accent, false);
    assert!(light_border.l < light_accent.l);
    assert!(light_border.l > light_accent.l - 0.18);

    let dark_accent = theme::semantic_color("sidebar-accent", true);
    let dark_border = sidebar_workspace_focus_border(dark_accent, true);
    assert!(dark_border.l > dark_accent.l);
}

#[test]
fn modifier_selected_sidebar_rows_use_stronger_contrast_than_active_rows() {
    let light_accent = theme::semantic_color("sidebar-accent", false);
    let dark_accent = theme::semantic_color("sidebar-accent", true);

    // Standard (non-frosted) sidebar increases contrast by shifting lightness.
    let light_active = sidebar_selected_session_background_for(light_accent, false, false);
    let light_move = sidebar_move_selected_background_for(light_accent, false, false);
    assert!(light_move.l < light_active.l);

    let dark_active = sidebar_selected_session_background_for(dark_accent, true, false);
    let dark_move = sidebar_move_selected_background_for(dark_accent, true, false);
    assert!(dark_move.l > dark_active.l);

    // Frosted-glass sidebar increases contrast by raising foreground wash alpha.
    let light_frosted_active = sidebar_selected_session_background_for(light_accent, false, true);
    let light_frosted_move = sidebar_move_selected_background_for(light_accent, false, true);
    assert!(light_frosted_move.a > light_frosted_active.a);

    let dark_frosted_active = sidebar_selected_session_background_for(dark_accent, true, true);
    let dark_frosted_move = sidebar_move_selected_background_for(dark_accent, true, true);
    assert!(dark_frosted_move.a > dark_frosted_active.a);
}

#[test]
fn sidebar_project_row_and_action_button_share_the_project_menu() {
    let source = crate::app::app_source();
    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");

    let row_menu = project
        .find(".context_menu(move |menu, window, cx|")
        .expect("the full project row should expose a context menu");
    let action_menu = project
        .find(".dropdown_menu(move |menu, window, cx|")
        .expect("the project action button should expose a menu");
    assert!(project[row_menu..].contains("Self::build_sidebar_project_menu("));
    assert!(project[action_menu..].contains("Self::build_sidebar_project_menu("));
    assert!(project.contains("let project_session_count = group"));
    assert!(project.contains("workspace.agent_summary.total"));
    assert!(project.contains("let project_session_count_badge = div()"));
    assert!(project.contains(".rounded_full()"));
    // While the row's context menu is open the row keeps the hover wash,
    // so the reader can see which project the menu's commands act on.
    assert!(
        project.contains("== Some(SidebarContextMenuTarget::Project(project_id_string.clone()))")
    );
    assert!(project.contains("theme::hover_wash(cx.theme().is_dark())"));

    // A folder row keeps the same wash while its own menu is open.
    let folder = source
        .split_once("    fn render_sidebar_folder(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn render_sidebar_project_appearance_popover(")
        })
        .map(|(body, _)| body)
        .expect("folder renderer should remain inspectable");
    assert!(folder.contains(".context_menu(move |menu, window, cx|"));
    assert!(folder.contains("== Some(SidebarContextMenuTarget::Folder(folder_id.clone()))"));
    assert!(folder.contains("theme::hover_wash(cx.theme().is_dark())"));
}

#[test]
fn sidebar_project_folder_and_group_rows_use_animated_hover_highlight() {
    let source = crate::app::app_source();
    let top_nav = source
        .split_once("    fn render_agent_sidebar_top_nav(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_sidebar_header("))
        .map(|(body, _)| body)
        .expect("sidebar top nav should remain inspectable");
    assert!(
        top_nav.contains("motion::hover_track_backdrop(")
            && top_nav.contains("SIDEBAR_TOP_NAV_HOVER_TRACK")
            && top_nav.contains("motion::hover_track_row_listener(")
            && top_nav.contains("motion::hover_track_row_prepaint("),
        "sidebar top nav should share a sliding hover highlight track"
    );

    let backdrop = source
        .split_once("impl Render for SidebarHoverBackdropView {")
        .and_then(|(_, tail)| tail.split_once("\n/// The terminal-mode"))
        .map(|(body, _)| body)
        .expect("sidebar hover backdrop view should remain inspectable");
    assert!(
        backdrop.contains("motion::hover_track_backdrop(")
            && backdrop.contains("SIDEBAR_SESSION_LIST_HOVER_TRACK")
            && backdrop.contains("theme::hover_wash(cx.theme().is_dark())"),
        "sidebar hover backdrop view should mount the shared sliding hover backdrop"
    );

    let list = source
        .split_once("    fn render_sidebar_session_list(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("sidebar session list should remain inspectable");
    assert!(
        list.contains("motion::hover_track_rows_prepaint_marker(")
            && list.contains("motion::hover_track_container_listener(")
            && list.contains("SIDEBAR_SESSION_LIST_HOVER_TRACK"),
        "sidebar session list should feed the decoupled sliding hover track"
    );

    for (name, start, end, key_ns) in [
        (
            "render_sidebar_group",
            "    fn render_sidebar_group(",
            "\n    fn build_sidebar_group_menu(",
            "\"sidebar-group\",",
        ),
        (
            "render_sidebar_folder",
            "    fn render_sidebar_folder(",
            "\n    fn render_sidebar_project_appearance_popover(",
            "\"sidebar-folder\",",
        ),
        (
            "render_sidebar_project",
            "    fn render_sidebar_project(",
            "\n    fn render_sidebar_workspace(",
            "\"sidebar-project\",",
        ),
    ] {
        let body = source
            .split_once(start)
            .and_then(|(_, tail)| tail.split_once(end))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{name} should remain inspectable"));
        assert!(
            body.contains("motion::hover_key(") && body.contains(key_ns),
            "{name} should allocate its own motion hover key"
        );
        assert!(
            body.contains("motion::hover_track_row_listener(")
                && body.contains("motion::hover_track_row_prepaint(")
                && body.contains("SIDEBAR_SESSION_LIST_HOVER_TRACK"),
            "{name} should drive the shared sliding hover highlight track"
        );
        assert!(
            body.contains("theme::hover_wash(cx.theme().is_dark())"),
            "{name} should keep theme::hover_wash for context-menu resting highlight"
        );
    }
}

/// Sidebar row highlight follows the open popup menu's lifetime rather than
/// pointer hover on the row: dismissing or releasing the bound menu clears
/// the highlight, while an older menu dismissing after a newer menu opened
/// must not clear the newer row's highlight.
#[gpui::test]
fn sidebar_context_menu_target_tracks_menu_dismiss_and_release(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let slot: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let stored = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let workbench = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *stored.borrow_mut() = Some(workbench.clone());
        gpui_component::Root::new(workbench, window, cx)
    });
    let workbench = slot
        .borrow()
        .clone()
        .expect("the window built the workbench");
    let weak = workbench.downgrade();

    // 1. Opening a menu sets the target; dismissing it (click outside,
    // Escape, or item click) clears the target.
    let menu_a = cx.update(|window, cx| {
        let menu = PopupMenu::build(window, cx, |menu, _, _| menu);
        VibexWorkbench::bind_sidebar_context_menu_target(
            &menu,
            SidebarContextMenuTarget::Project("project-a".to_string()),
            &weak,
            window,
            cx,
        );
        menu
    });
    workbench.read_with(cx, |this, _| {
        assert_eq!(
            this.sidebar_context_menu_target,
            Some(SidebarContextMenuTarget::Project("project-a".to_string()))
        );
    });
    menu_a.update(cx, |_, cx| cx.emit(DismissEvent));
    workbench.read_with(cx, |this, _| {
        assert_eq!(this.sidebar_context_menu_target, None);
    });

    // 2. Right-clicking a second row before the first menu finishes
    // dismissing must keep the second row's highlight intact when the
    // first menu later dismisses and drops.
    let (menu_1, menu_2) = cx.update(|window, cx| {
        let first = PopupMenu::build(window, cx, |menu, _, _| menu);
        VibexWorkbench::bind_sidebar_context_menu_target(
            &first,
            SidebarContextMenuTarget::Folder("folder-1".to_string()),
            &weak,
            window,
            cx,
        );
        let second = PopupMenu::build(window, cx, |menu, _, _| menu);
        VibexWorkbench::bind_sidebar_context_menu_target(
            &second,
            SidebarContextMenuTarget::Session("session-2".to_string()),
            &weak,
            window,
            cx,
        );
        (first, second)
    });
    menu_1.update(cx, |_, cx| cx.emit(DismissEvent));
    drop(menu_1);
    cx.run_until_parked();
    workbench.read_with(cx, |this, _| {
        assert_eq!(
            this.sidebar_context_menu_target,
            Some(SidebarContextMenuTarget::Session("session-2".to_string()))
        );
    });
    menu_2.update(cx, |_, cx| cx.emit(DismissEvent));
    workbench.read_with(cx, |this, _| {
        assert_eq!(this.sidebar_context_menu_target, None);
    });

    // 3. If a menu entity is dropped without emitting DismissEvent,
    // observe_release still clears the stale row highlight.
    {
        let menu_3 = cx.update(|window, cx| {
            let menu = PopupMenu::build(window, cx, |menu, _, _| menu);
            VibexWorkbench::bind_sidebar_context_menu_target(
                &menu,
                SidebarContextMenuTarget::Group("group-3".to_string()),
                &weak,
                window,
                cx,
            );
            menu
        });
        workbench.read_with(cx, |this, _| {
            assert_eq!(
                this.sidebar_context_menu_target,
                Some(SidebarContextMenuTarget::Group("group-3".to_string()))
            );
        });
        drop(menu_3);
    }
    cx.update(|_, _| {});
    cx.run_until_parked();
    workbench.read_with(cx, |this, _| {
        assert_eq!(this.sidebar_context_menu_target, None);
    });
}

#[test]
fn sidebar_context_menu_targets_bind_to_menu_lifetime_not_row_hover() {
    let source = crate::app::app_source();
    let project_menu = source
        .split_once("    fn build_sidebar_project_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_workspace_menu("))
        .map(|(body, _)| body)
        .expect("project menu builder should remain inspectable");
    assert!(project_menu.contains("Self::bind_sidebar_context_menu_target_for_runtime("));

    let folder_menu = source
        .split_once("    fn build_sidebar_folder_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_root_children("))
        .map(|(body, _)| body)
        .expect("folder menu builder should remain inspectable");
    assert!(folder_menu.contains("Self::bind_sidebar_context_menu_target_for_runtime("));

    let group_menu = source
        .split_once("    fn build_sidebar_group_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_folder("))
        .map(|(body, _)| body)
        .expect("group menu builder should remain inspectable");
    assert!(group_menu.contains("Self::bind_sidebar_context_menu_target_for_runtime("));

    let session_row = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    assert!(session_row.contains("Self::bind_sidebar_context_menu_target_for_runtime("));

    // Clearing the target from `on_hover` drops the highlight as soon as
    // the pointer moves from the row onto the popup menu itself.
    for (name, start, end) in [
        (
            "render_sidebar_group",
            "    fn render_sidebar_group(",
            "\n    fn build_sidebar_group_menu(",
        ),
        (
            "render_sidebar_folder",
            "    fn render_sidebar_folder(",
            "\n    fn render_sidebar_project_appearance_popover(",
        ),
        (
            "render_sidebar_project",
            "    fn render_sidebar_project(",
            "\n    fn render_sidebar_workspace(",
        ),
        (
            "render_sidebar_session",
            "    fn render_sidebar_session(",
            "\n    fn render_runtime_choice_popover(",
        ),
    ] {
        let body = source
            .split_once(start)
            .and_then(|(_, tail)| tail.split_once(end))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{name} should remain inspectable"));
        assert!(
            !body.contains(
                "if !hovered {\n                    this.clear_sidebar_context_menu_target"
            ) && !body.contains(
                "if !*hovered {\n                    this.clear_sidebar_context_menu_target"
            ),
            "{name} must not clear sidebar_context_menu_target from row hover"
        );
    }
}

/// The project row's trailing mark counts only live work, and a project
/// with nothing running paints no mark at all: the total-session badge
/// beside the name already says how many sessions exist.
#[test]
fn sidebar_project_row_shows_running_sessions_only_when_any_run() {
    let source = crate::app::app_source();
    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");

    assert!(project.contains("workspace.agent_summary.running"));
    assert!(project.contains("(!renaming && project_running_session_count > 0).then("));
    assert!(project.contains("sidebar-project-running-"));
    assert!(project.contains("locale::text(\"running\", \"运行中\", \"執行中\")"));
    assert!(project.contains(".when_some(project_running_session_mark,"));
    // The project row ends at the list's right edge, so its mark and action
    // cluster keep the same trailing insets the session rows use.
    assert!(project.contains(".right_2()"));
    assert!(project.contains(".right_1()"));
    assert!(project.contains(".ml(px(SIDEBAR_ROW_ICON_SLOT_OVERHANG))"));
}

#[test]
fn sidebar_group_rows_only_toggle_without_moving_the_workbench_focus() {
    let source = crate::app::app_source();
    let project_toggle = source
        .split_once("    fn activate_and_toggle_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_sidebar_project("))
        .map(|(body, _)| body)
        .expect("project toggle should remain inspectable");
    assert!(project_toggle.contains("self.sidebar_state.collapsed_ids"));
    assert!(!project_toggle.contains("self.select_session("));
    assert!(!project_toggle.contains("self.activate_workspace("));
    assert!(!project_toggle.contains("self.sidebar_activation_session("));

    let workspace_toggle = source
        .split_once("    fn activate_and_toggle_sidebar_workspace(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn set_sidebar_organization_drop_target_for_runtime(")
        })
        .map(|(body, _)| body)
        .expect("workspace toggle should remain inspectable");
    assert!(workspace_toggle.contains("collapsed_workspace_ids"));
    assert!(!workspace_toggle.contains("self.select_session("));
    assert!(!workspace_toggle.contains("self.activate_workspace("));
    assert!(!workspace_toggle.contains("self.sidebar_activation_session("));

    // Selecting a Session is the only thing that moves the Workspace focus,
    // which is what keeps the right rail on the Session's project.
    let session_selection = source
        .split_once("    fn select_session_with_history(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_timeline("))
        .map(|(body, _)| body)
        .expect("session selection should remain inspectable");
    assert!(session_selection.contains("self.ui_state.workbench.selected_workspace_id ="));
}

#[test]
fn sidebar_project_import_seeds_the_project_search_query() {
    let source = crate::app::app_source();
    let menu = source
        .split_once("    fn build_sidebar_project_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_workspace_menu("))
        .map(|(body, _)| body)
        .expect("project menu should remain inspectable");

    // The imported-history search must match the project as the importer
    // lists it, which is the directory name — not the localized label the
    // menu itself shows.
    assert!(menu.contains("let import_project_name = target.project_search_name.clone();"));
    assert!(menu.contains("Some(import_project_name.clone())"));
}

#[test]
fn sidebar_project_logo_picker_is_anchored_and_reachable_from_the_menu() {
    let source = crate::app::app_source();
    let picker = source
        .split_once("    fn render_sidebar_project_appearance_popover(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("project logo picker should remain inspectable");
    let project = source
        .split_once("    fn render_sidebar_project(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_workspace("))
        .map(|(body, _)| body)
        .expect("project renderer should remain inspectable");
    let menu = source
        .split_once("    fn build_sidebar_project_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_root_menu("))
        .map(|(body, _)| body)
        .expect("project menu should remain inspectable");

    assert!(picker.contains("Popover::new(rt.scoped_id(\"sidebar-project-logo-popover\""));
    assert!(picker.contains(".anchor(Anchor::TopLeft)"));
    assert!(picker.contains("for logo in SidebarProjectLogo::ALL"));
    assert!(picker.contains(".flex_wrap()"));
    assert!(picker.contains("for color in SidebarProjectLogoColor::ALL"));
    assert!(picker.contains("this.set_sidebar_project_logo_for_runtime("));
    assert!(picker.contains("this.auto_select_sidebar_project_logo_for_runtime("));
    assert!(picker.contains("this.randomize_sidebar_project_logo_for_runtime("));
    assert!(picker.contains("this.set_sidebar_project_logo_color_for_runtime("));
    assert!(picker.contains("this.choose_sidebar_project_custom_logo_for_runtime("));
    assert!(picker.contains("this.clear_sidebar_project_custom_logo_for_runtime("));
    assert!(picker.contains("Upload image"));
    let chooser = source
        .split_once("    fn choose_sidebar_project_custom_logo_for_runtime(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn render_sidebar_project_appearance_popover(")
        })
        .map(|(body, _)| body)
        .expect("project logo chooser should remain inspectable");
    assert!(chooser.contains("\"svg\""));
    assert!(project.contains("sidebar-project-logo-trigger-"));
    assert!(project.contains("render_sidebar_project_appearance_popover("));
    assert!(menu.contains("Customize Logo"));
    assert!(menu.contains("set_sidebar_project_appearance_popover_for_runtime("));
}

#[test]
fn sidebar_project_logo_catalog_includes_the_extended_builtin_set() {
    assert_eq!(SidebarProjectLogo::ALL.len(), 24);
    for logo in SidebarProjectLogo::ALL {
        assert!(!sidebar_project_logo_label(logo).is_empty());
        let _ = sidebar_project_logo_icon(logo);
    }
    assert!(SidebarProjectLogo::ALL.contains(&SidebarProjectLogo::Folder));
    assert!(SidebarProjectLogo::ALL.contains(&SidebarProjectLogo::Workflow));
    assert!(SidebarProjectLogo::ALL.contains(&SidebarProjectLogo::Package));
}

#[test]
fn new_projects_receive_an_accent_color_and_auto_or_random_logo() {
    let source = crate::app::app_source();
    let chooser = source
        .split_once("    fn choose_project_for_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn resolve_permission("))
        .map(|(body, _)| body)
        .expect("new project selection should remain inspectable");

    assert!(chooser.contains("let is_new_project = this"));
    // The temporary session project is the one new project that must not be
    // given a random accent: its own default mark and colour would be
    // outranked by the stored pick.
    assert!(chooser.contains("if is_new_project && !summary.project.is_temporary() {"));
    assert!(chooser.contains("sidebar_project_logo_for_new_project("));
    assert!(chooser.contains("sidebar_project_logo_color_for_new_project(&project_id)"));

    let mut distinct_logos = std::collections::BTreeSet::new();
    for index in 0..64 {
        let project_id = ProjectId::parse(format!("project_random_color_{index}"))
            .expect("test project id should be valid");
        let color = sidebar_project_logo_color_for_new_project(&project_id);
        assert_ne!(color, SidebarProjectLogoColor::Neutral);
        assert!(SidebarProjectLogoColor::ALL.contains(&color));

        let fallback_logo = sidebar_project_logo_for_new_project(&project_id, "acme");
        assert!(SidebarProjectLogo::ALL.contains(&fallback_logo));
        distinct_logos.insert(format!("{fallback_logo:?}"));

        // A descriptive name always picks its matched icon regardless of id.
        assert_eq!(
            sidebar_project_logo_for_new_project(&project_id, "postgres-db"),
            SidebarProjectLogo::Database
        );
    }
    assert!(
        distinct_logos.len() > 8,
        "unmatched project names should distribute across built-in logos"
    );
}

#[test]
fn sidebar_project_logo_matches_project_names_and_randomizes_distinctly() {
    assert_eq!(
        split_project_name_tokens("myDBService-v2_HTTPServer"),
        vec!["my", "db", "service", "v2", "http", "server"]
    );

    let cases = [
        ("user-postgres-db", SidebarProjectLogo::Database),
        ("UserDatabase", SidebarProjectLogo::Database),
        ("用户数据库", SidebarProjectLogo::Database),
        ("rustCLI", SidebarProjectLogo::Terminal),
        ("ai-copilot", SidebarProjectLogo::Sparkles),
        ("docs-site", SidebarProjectLogo::Book),
        ("产品文档", SidebarProjectLogo::Book),
        ("design-system", SidebarProjectLogo::Palette),
        ("analytics-reports", SidebarProjectLogo::Chart),
        ("perf-benchmark", SidebarProjectLogo::Gauge),
        ("ci-pipeline", SidebarProjectLogo::Workflow),
        ("rust-sdk", SidebarProjectLogo::Package),
        ("wasm-engine", SidebarProjectLogo::Cpu),
        ("api-gateway", SidebarProjectLogo::Server),
        ("company-website", SidebarProjectLogo::Globe),
        ("官网门户", SidebarProjectLogo::Globe),
        ("starter-template", SidebarProjectLogo::Rocket),
        ("dev-scripts", SidebarProjectLogo::Wrench),
        ("mobile-app", SidebarProjectLogo::Layers),
        ("crm-admin", SidebarProjectLogo::Briefcase),
        ("json-parser", SidebarProjectLogo::Braces),
        ("online-store", SidebarProjectLogo::Gift),
        ("chat-channels", SidebarProjectLogo::Hash),
        ("sandbox-backup", SidebarProjectLogo::Box),
        ("git-worktree", SidebarProjectLogo::GitBranch),
        ("team-monorepo", SidebarProjectLogo::Boxes),
        ("local-files", SidebarProjectLogo::Folder),
        ("typescript-editor", SidebarProjectLogo::Code),
    ];
    for (name, expected) in cases {
        assert_eq!(
            sidebar_project_logo_for_name(name),
            Some(expected),
            "unexpected logo match for project name `{name}`"
        );
    }

    // Generic names and partial substrings inside unrelated words should not false-match.
    for generic in ["vibex", "acme", "foobar", "train", "mail", "brain"] {
        assert_eq!(
            sidebar_project_logo_for_name(generic),
            None,
            "generic name `{generic}` should fall back to random selection"
        );
    }

    for current in SidebarProjectLogo::ALL {
        let next = sidebar_project_logo_random_distinct(Some(current));
        assert!(SidebarProjectLogo::ALL.contains(&next));
        assert_ne!(next, current);
    }
}

#[test]
fn batch_session_delete_exits_selection_and_updates_the_sidebar_optimistically() {
    let source = crate::app::app_source();
    // The batch bar and a shift/ctrl selection share one deletion path, and
    // it leaves selection mode before it removes anything.
    let deletion = source
        .split_once("    fn delete_sessions(")
        .and_then(|(_, tail)| tail.split_once("\n    fn optimistically_remove_sessions("))
        .map(|(body, _)| body)
        .expect("session deletion should remain inspectable");
    let exit_batch = deletion
        .find("self.sidebar_batch_mode = false;")
        .expect("batch deletion should exit selection mode");
    let optimistic_remove = deletion
        .find(
            "self.optimistically_remove_sessions(&session_id_set, SidebarSessionRemoval::Delete);",
        )
        .expect("deletion should remove deleted rows locally");
    let repaint = deletion
        .find("cx.notify();\n        let generation")
        .expect("deletion should repaint before background deletion");
    let background_delete = deletion
        .find("let runner = gpui_tokio::Tokio::spawn")
        .expect("authoritative deletion should remain asynchronous");
    assert!(exit_batch < optimistic_remove);
    assert!(optimistic_remove < repaint);
    assert!(repaint < background_delete);
    assert!(deletion.contains("self.finish_optimistic_session_deletion("));
    assert!(deletion.contains("self.pending_session_deletion_ids"));
    assert!(!deletion.contains("self.agent_action_pending = true;"));
    assert!(!deletion.contains("!self.optimistically_removed_session_ids.is_empty()"));

    let optimistic_state = source
        .split_once("    fn optimistically_remove_sessions(")
        .and_then(|(_, tail)| tail.split_once("\n    fn forget_session_row("))
        .map(|(body, _)| body)
        .expect("optimistic session removal should remain inspectable");
    // The row is hidden by the set that matches the removal: a deletion's
    // bookkeeping outlives the mutation, an archive's does not. The teardown
    // itself is shared with the live snapshot an archive elsewhere arrives
    // as, so it lives in `forget_session_row` below.
    assert!(optimistic_state.contains("optimistically_removed_session_ids"));
    assert!(optimistic_state.contains("optimistically_archived_session_ids"));
    assert!(optimistic_state.contains("self.forget_session_row(session_id);"));
    assert!(optimistic_state.contains("self.reconcile_sidebar_state();"));
    assert!(optimistic_state.contains("self.publish_sidebar_invalidation();"));

    let teardown = source
        .split_once("    fn forget_session_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn confirm_delete_project("))
        .map(|(body, _)| body)
        .expect("the session row teardown should remain inspectable");
    assert!(teardown.contains("self.sessions\n            .retain"));
    assert!(teardown.contains("self.session_views\n            .retain"));
    assert!(teardown.contains("self.session_view_lru\n            .retain"));
    assert!(teardown.contains("self.selected_session_id = None;"));
    // A removal that takes the page the reader is on hands the workbench
    // the New Session home, and only from the tab that was showing it.
    let selection_cleared = teardown
        .find("self.selected_session_id = None;")
        .expect("removal should clear the removed session's selection");
    let home_opened = teardown
        .find("self.new_session_open = true;")
        .expect("removal should open the New Session home");
    let deferred = teardown
        .find("self.session_removal_new_session_pending = true;")
        .expect("the window-aware half of the navigation should be deferred");
    assert!(selection_cleared < home_opened);
    assert!(home_opened < deferred);
    assert!(teardown.contains("session_removal_opens_new_session_home("));

    let completion = source
        .split_once("    fn finish_optimistic_session_deletion(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Applies the answer to a deletion batch"))
        .map(|(body, _)| body)
        .expect("optimistic deletion completion should remain inspectable");
    assert!(completion.contains(".detach();"));
    assert!(completion.contains("this.optimistic_session_deletion_reconciliation_pending = true;"));
    assert!(completion.contains("this.settle_optimistic_session_deletion("));
    assert!(completion.contains("let committed = matches!(outcome, Ok(Ok(())));"));
    assert!(completion.contains("if should_reconcile {"));
    assert!(!completion.contains("this.agent_action_pending = false;"));
    assert!(completion.contains("this.load_agent_overview(cx);"));
    // The archived page is a second list holding the same rows, so a
    // settled deletion re-reads it whether the batch committed or failed.
    assert!(completion.contains("this.archived_sessions = None;"));
    assert!(completion.contains("this.load_archived_sessions(cx);"));
    assert!(
        !completion.contains("Ok(Ok(())) => {\n"),
        "a committed batch must not be the only case that refreshes the page"
    );

    // The answer decides the tombstone: a committed deletion is permanent,
    // a failed one only ever hid its rows optimistically.
    let settle = source
        .split_once("    fn settle_optimistic_session_deletion(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Moves a session out of the sidebar"))
        .map(|(body, _)| body)
        .expect("the deletion settle should remain inspectable");
    assert!(settle.contains("self.pending_session_deletion_ids"));
    assert!(settle.contains(".retain("));
    assert!(settle.contains("self.deleted_session_ids"));
    assert!(settle.contains("self.optimistically_removed_session_ids"));
    assert!(settle.contains("if committed {"));

    // "Delete all" is a batch, not a loop of single deletions. A batch owns
    // one pending set, one optimistic removal and one reconciliation, so no
    // row of the page depends on its own request winning a race with the
    // rest; the page the reader confirmed is read back once when it settles.
    let delete_all = source
        .split_once("    fn delete_all_archived_sessions(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_auto_archive_after_days("))
        .map(|(body, _)| body)
        .expect("the archived page's delete-all should remain inspectable");
    assert!(delete_all.contains("self.delete_sessions(session_ids, cx);"));
    assert!(
        !delete_all.contains("self.delete_session("),
        "delete-all must not fan out into one deletion request per row"
    );

    // The teardown takes the row off the archived page too: it is a list of
    // its own, and a row deleted from it is gone from every list at once.
    assert!(teardown.contains("self.archived_sessions.as_mut()"));
    assert!(teardown.contains("archived.retain("));
}

/// A child Agent's timeline is folded from every item the child holds, and
/// a subagent run reaches tens of thousands of them. The rail renders on
/// every streamed chunk of every session, so the fold has to be reused
/// until the child's own content moves.
#[test]
fn child_agent_projection_is_reused_until_the_timeline_changes() {
    let session_id = VibexSessionId::parse("session_child_projection").expect("session id");
    let mut state = ChildAgentTimelineState::new(session_id.clone());
    state.session = Some(child_agent_session(&session_id, AgentSessionState::Idle));
    state.timeline.replace_authoritative(
        session_id.clone(),
        [
            timeline_item_with_payload(
                &session_id,
                1,
                TimelineSource::User,
                TimelinePayload::UserMessage(UserMessagePayload {
                    text: "read the readme".into(),
                    ..Default::default()
                }),
            ),
            timeline_item_with_payload(
                &session_id,
                2,
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: "done".into(),
                    is_final: true,
                }),
            ),
        ],
    );

    let first = state.turns_projection(ReasoningDisplayMode::LatestAtBottom);
    let second = state.turns_projection(ReasoningDisplayMode::LatestAtBottom);
    assert_eq!(first.len(), 1);
    assert!(Rc::ptr_eq(&first, &second));

    state.timeline.apply_live(TimelineLiveEvent {
        session_id: session_id.clone(),
        sequence: 3,
        item: timeline_item_with_payload(
            &session_id,
            3,
            TimelineSource::Agent,
            TimelinePayload::Reasoning(ReasoningPayload {
                text: "checking".into(),
                is_final: false,
            }),
        ),
    });
    let streamed = state.turns_projection(ReasoningDisplayMode::LatestAtBottom);
    assert!(!Rc::ptr_eq(&first, &streamed));

    // The rows half answers a different question and keeps its own key, so
    // a rail that never asked for rows still has none cached.
    assert!(state.rows_projection().len() >= 2);
    assert!(state.projection.rows.is_some());
}

/// The rail renders turns and a delegation preview renders rows. Folding
/// the other half cost as much as the half being read.
#[test]
fn child_agent_snapshot_projects_only_the_half_that_was_asked_for() {
    let session_id = VibexSessionId::parse("session_child_parts").expect("session id");
    let mut state = ChildAgentTimelineState::new(session_id.clone());
    state.session = Some(child_agent_session(&session_id, AgentSessionState::Idle));
    state.timeline.replace_authoritative(
        session_id.clone(),
        [timeline_item_with_payload(
            &session_id,
            1,
            TimelineSource::Agent,
            TimelinePayload::AgentMessage(AgentMessagePayload {
                text: "done".into(),
                is_final: true,
            }),
        )],
    );

    let turns = child_agent_snapshot_from_state(
        &mut state,
        ChildAgentSnapshotParts::Turns,
        ReasoningDisplayMode::LatestAtBottom,
    );
    assert_eq!(turns.turns.len(), 1);
    assert!(turns.rows.is_empty());
    assert!(state.projection.rows.is_none());

    let rows = child_agent_snapshot_from_state(
        &mut state,
        ChildAgentSnapshotParts::Rows,
        ReasoningDisplayMode::LatestAtBottom,
    );
    assert_eq!(rows.rows.len(), 1);
    assert!(rows.turns.is_empty());
}

#[test]
fn timeline_item_at_sequence_finds_only_the_item_at_that_sequence() {
    let session_id = VibexSessionId::parse("session_sequence_lookup").expect("session id");
    let items = [3, 5, 8]
        .into_iter()
        .map(|sequence| {
            timeline_item_with_payload(
                &session_id,
                sequence,
                TimelineSource::Agent,
                TimelinePayload::AgentMessage(AgentMessagePayload {
                    text: format!("item {sequence}"),
                    is_final: true,
                }),
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(
        timeline_item_at_sequence(&items, 5).map(|item| item.sequence),
        Some(5)
    );
    assert!(timeline_item_at_sequence(&items, 4).is_none());
    assert!(timeline_item_at_sequence(&items, 9).is_none());
    assert!(timeline_item_at_sequence(&items, 0).is_none());
}

/// The rail must ask for the turns it renders and the preview for the rows
/// it renders: reading the wrong half is what made the panel re-fold a
/// child's whole timeline on every frame.
#[test]
fn child_agent_surfaces_request_the_projection_half_they_render() {
    let source = crate::app::app_source();
    let rail = source
        .split_once("    fn render_child_agent_timeline_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_timeline_row("))
        .map(|(body, _)| body)
        .expect("child Agent rail should remain inspectable");
    assert!(rail.contains("ChildAgentSnapshotParts::Turns"));

    let preview = source
        .split_once("    fn render_agent_delegation_card(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_child_agent_timeline_row("))
        .map(|(body, _)| body)
        .expect("delegation card should remain inspectable");
    assert!(preview.contains("ChildAgentSnapshotParts::Rows"));

    let fallback = source
        .split_once("    fn render_child_agent_full_timeline(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_child_agent_timeline_panel("))
        .map(|(body, _)| body)
        .expect("child Agent full timeline should remain inspectable");
    assert!(fallback.contains("ChildAgentSnapshotParts::Rows"));
}

#[test]
fn child_agent_panels_keep_internal_session_snapshots_outside_the_sidebar() {
    let source = crate::app::app_source();
    let child_state = source
        .split_once("struct ChildAgentTimelineState {")
        .and_then(|(_, tail)| tail.split_once("\n}\n\nimpl ChildAgentTimelineState"))
        .map(|(body, _)| body)
        .expect("child Agent state should remain inspectable");
    assert!(child_state.contains("session: Option<AgentSession>"));

    let child_loader = source
        .split_once("    fn ensure_child_agent_timeline(")
        .and_then(|(_, tail)| tail.split_once("\n    fn apply_child_agent_timeline_events("))
        .map(|(body, _)| body)
        .expect("child Agent loader should remain inspectable");
    assert!(child_loader.contains("fetch_child_agent_session_snapshot_via_backend("));
    assert!(child_loader.contains("state.session = Some(session);"));

    let child_label = source
        .split_once("    fn child_agent_session_label(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_delegation_card("))
        .map(|(body, _)| body)
        .expect("child Agent tab label should remain inspectable");
    assert!(child_label.contains("self.child_agent_timelines"));
    assert!(child_label.contains("state.session.as_ref()"));
    assert!(!child_label.contains("self.sessions"));

    let optimistic_delete = source
        .split_once("    fn forget_session_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn confirm_delete_project("))
        .map(|(body, _)| body)
        .expect("optimistic deletion should remain inspectable");
    assert!(optimistic_delete.contains("self.clear_child_agent_context();"));
}

#[test]
fn single_session_delete_updates_the_sidebar_before_background_deletion() {
    let source = crate::app::app_source();
    let deletion = source
        .split_once("    fn delete_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn confirm_delete_selected_sessions("))
        .map(|(body, _)| body)
        .expect("single session deletion should remain inspectable");
    let optimistic_remove = deletion
        .find(
            "self.optimistically_remove_sessions(&session_id_set, SidebarSessionRemoval::Delete);",
        )
        .expect("single deletion should remove the row locally");
    let repaint = deletion
        .find("cx.notify();\n        let generation")
        .expect("single deletion should repaint before background deletion");
    let background_delete = deletion
        .find("let runner = gpui_tokio::Tokio::spawn")
        .expect("authoritative deletion should remain asynchronous");

    assert!(optimistic_remove < repaint);
    assert!(repaint < background_delete);
    assert!(deletion.contains("self.finish_optimistic_session_deletion("));
    assert!(deletion.contains("self.pending_session_deletion_ids"));
    assert!(!deletion.contains("self.agent_action_pending = true;"));
}

#[test]
fn session_delete_controls_use_per_session_pending_state() {
    let source = crate::app::app_source();
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    let menu = session
        .split_once("PopupMenuItem::new(delete_label")
        .and_then(|(_, tail)| tail.split_once(".on_click(move |_, window, cx|"))
        .map(|(body, _)| body)
        .expect("sidebar session delete menu item should remain inspectable");
    assert!(menu.contains(".disabled(!editable || session_deletion_pending)"));
    assert!(!menu.contains("mutation_pending"));
}

/// The row's trailing hover action is archive, not delete: archiving is the
/// more frequent of the two and is reversible, so it is the one the pointer
/// reveals. Deletion stays in the row menu behind its confirmation.
#[test]
fn sidebar_session_hover_actions_archive_instead_of_delete() {
    let source = crate::app::app_source();
    let row_actions = source
        .split_once("\"sidebar-session-actions-{session_id_string}\"")
        .and_then(|(_, tail)| {
            tail.split_once("if let (Some(offset), Some(animation_id)) = (reorder_offset")
        })
        .map(|(body, _)| body)
        .expect("sidebar session row actions should remain inspectable");

    assert!(
        row_actions.contains("\"sidebar-archive-{session_id_string}\""),
        "the hover action should archive the row"
    );
    assert!(row_actions.contains("icons/vibex/package.svg"));
    assert!(row_actions.contains(".disabled(session_archive_pending)"));
    assert!(row_actions.contains("this.archive_session(archive_session_id.clone(), cx)"));
    assert!(
        !row_actions.contains("trash-2.svg") && !row_actions.contains("confirm_delete_session"),
        "deleting from a hover button needs a confirmation and does not belong there"
    );
}

/// A sidebar row has no timeline position of its own, so its fork item asks
/// the authority for the tip of that row's session instead of the selected
/// session's cut.
#[test]
fn sidebar_session_menu_forks_its_own_row_at_the_tip() {
    let source = crate::app::app_source();
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    let fork = session
        .split_once("PopupMenuItem::new(fork_label")
        .and_then(|(_, tail)| tail.split_once("PopupMenuItem::new(delete_label"))
        .map(|(body, _)| body)
        .expect("sidebar fork item should remain inspectable");

    assert!(fork.contains(".icon(sidebar_icon(\"icons/vibex/git-branch.svg\"))"));
    assert!(fork.contains(".disabled(fork_disabled)"));
    assert!(fork.contains(".on_click(move |_, window, cx|"));
    assert!(fork.contains("fork_id.clone()"));
    assert!(fork.contains("ForkAgentSessionRequest::AT_TIP"));
    assert!(fork.contains("this.fork_session_at("));
    assert!(!fork.contains("self.selected_session_id"));

    let context = session
        .split_once("let context_fork_id = session.id.clone();")
        .and_then(|(_, tail)| tail.split_once("let fork_label"))
        .map(|(body, _)| body)
        .expect("the fork item should target the row's own session");
    assert!(context.contains("self.fork_session_pending"));
    assert!(context.contains("session_deletion_pending"));
}

/// The row menu archives without destroying: the item is the reversible
/// half of the delete below it, and a right click inside a shift/ctrl
/// selection archives that selection instead of the clicked row alone.
#[test]
fn sidebar_session_menu_archives_the_row_or_the_selection() {
    let source = crate::app::app_source();
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");
    let archive = session
        .split_once("PopupMenuItem::new(archive_label")
        .and_then(|(_, tail)| tail.split_once("PopupMenuItem::new(delete_label"))
        .map(|(body, _)| body)
        .expect("the sidebar archive item should remain inspectable");

    assert!(archive.contains(".icon(sidebar_icon(\"icons/vibex/package.svg\"))"));
    assert!(archive.contains(".disabled(!editable || archive_pending)"));
    assert!(archive.contains("archive_targets.clone()"));
    assert!(archive.contains("Some(session_ids) =>"));
    assert!(archive.contains("this.archive_sessions(session_ids, cx)"));
    assert!(archive.contains(".archive_session(archive_id.clone(), cx)"));
}

/// An archive takes a row off the sidebar without destroying it, so the
/// optimistic removal may not outlive the mutation that created it: an id
/// left behind would keep filtering the restored session out of every
/// authoritative list, and the restore would put nothing back.
#[test]
fn archiving_hides_a_session_row_only_until_the_mutation_settles() {
    let source = crate::app::app_source();
    let archive = source
        .split_once("    fn begin_session_archive(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_optimistic_session_archive("))
        .map(|(body, _)| body)
        .expect("the archive path should remain inspectable");
    assert!(archive.contains(
        "self.optimistically_remove_sessions(&session_id_set, SidebarSessionRemoval::Archive);"
    ));
    // Archiving is not deleting: the deletion bookkeeping is what keeps a
    // session invisible after the runtime has already put it back.
    assert!(!archive.contains("optimistically_removed_session_ids"));

    let completion = source
        .split_once("    fn finish_optimistic_session_archive(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Stops hiding the rows of an archive"))
        .map(|(body, _)| body)
        .expect("archive completion should remain inspectable");
    assert!(completion.contains("this.settle_optimistic_session_archive(&session_ids);"));
    assert!(completion.contains("this.load_archived_sessions(cx);"));
    // A failure reconciles through the ordinary list; clearing the deletion
    // reconciliation here would also drop concurrent deletions' marks.
    assert!(completion.contains("this.load_agent_overview(cx);"));
    assert!(!completion.contains("optimistic_session_deletion_reconciliation_pending"));

    let settle = source
        .split_once("    fn settle_optimistic_session_archive(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Puts an archived session back on the sidebar.")
        })
        .map(|(body, _)| body)
        .expect("the archive settle should remain inspectable");
    assert!(settle.contains("self.optimistically_archived_session_ids"));
    assert!(settle.contains(".retain("));
}

/// A right click inside a shift/ctrl selection makes every session command
/// act on the whole selection, and the commands that cannot speak for a
/// selection leave the menu.
#[test]
fn multi_selected_sessions_batch_the_row_menu() {
    let source = crate::app::app_source();
    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_choice_popover("))
        .map(|(body, _)| body)
        .expect("session row renderer should remain inspectable");

    assert!(session.contains("self.sidebar_batch_selection(&session_item)"));

    for batch_command in [
        "set_auto_continue_enabled_for_sessions(",
        "resume_auto_continue_for_sessions(",
        ".set_sessions_pinned(",
        "fork_sessions_at(",
        "archive_sessions(",
        "confirm_delete_sessions(",
    ] {
        assert!(
            session.contains(batch_command),
            "a multi-selection should run {batch_command} over every selected row"
        );
    }

    // The group item is always offered for a selection, and it only acts
    // when the rows share a Worktree.
    assert!(session.contains(".disabled(selection_group_creation.is_none())"));
    assert!(session.contains("this.remove_sessions_from_groups_from_menu("));
    assert!(session.contains("this.add_sessions_to_group_from_menu("));

    // Renaming one row out of a selection would leave the rest behind.
    let rename = session
        .split_once("if batch_ids.is_none() {")
        .and_then(|(_, tail)| tail.split_once("PopupMenuItem::new(fork_label"))
        .map(|(body, _)| body)
        .expect("the rename item should be gated on a single session");
    assert!(rename.contains("PopupMenuItem::new(strings.sidebar_rename)"));
    assert!(rename.contains("this.begin_sidebar_rename("));
    assert!(!rename.contains("batch_ids.clone()"));
}

/// Entering batch mode from a shift/ctrl selection checks every row the user
/// already picked instead of starting from an empty list.
#[test]
fn batch_mode_carries_the_multi_selection_into_its_checkboxes() {
    let source = crate::app::app_source();
    let toggle = source
        .split_once("    fn toggle_sidebar_batch_mode(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_all_batch_sessions("))
        .map(|(body, _)| body)
        .expect("batch mode toggle should remain inspectable");

    assert!(toggle.contains("sidebar_move_selection_items()"));
    assert!(toggle.contains("self.sidebar_state.selected_ids = carried;"));
    assert!(toggle.contains("self.sidebar_state.clear_selection();"));
}

/// A batch fork forks one row per settled fork, because a fork owns the
/// window-wide action lock until its runtime settles.
#[test]
fn batch_forks_drain_one_settled_fork_at_a_time() {
    let source = crate::app::app_source();
    let queue = source
        .split_once("    fn fork_sessions_at(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Forks `source_session_id` at `through_sequence`.")
        })
        .map(|(body, _)| body)
        .expect("batch fork queue should remain inspectable");
    assert!(queue.contains("self.queued_fork_session_ids = queued;"));
    assert!(queue.contains("self.start_queued_fork_session(window, cx);"));
    assert!(queue.contains("pending_session_deletion_ids"));

    let chain = queue
        .split_once("    fn start_queued_fork_session(")
        .map(|(_, body)| body)
        .expect("queued fork chain should remain inspectable");
    assert!(chain.contains("self.queued_fork_session_ids.pop_front()"));
    assert!(chain.contains("registered_session(source_session_id.as_str())"));
    assert!(chain.contains("ForkAgentSessionRequest::AT_TIP"));

    let fork = source
        .split_once("    fn fork_session_at(")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_inline_user_message_edit("))
        .map(|(body, _)| body)
        .expect("fork session action should remain inspectable");
    assert_eq!(
        fork.matches("this.start_queued_fork_session(window, cx);")
            .count(),
        1,
        "the local fork completion should drain the queue"
    );

    let remote = source
        .split_once("    fn fork_session_at_remote(")
        .and_then(|(_, tail)| tail.split_once("\n    fn cancel_runtime_switch("))
        .map(|(body, _)| body)
        .expect("remote fork should remain inspectable");
    assert!(remote.contains("this.start_queued_fork_session(window, cx);"));
}

#[test]
fn session_rename_invalidates_the_sidebar_projection_cache() {
    let source = crate::app::app_source();
    let rename = source
        .split_once("    fn rename_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn confirm_delete_session("))
        .map(|(body, _)| body)
        .expect("session rename should remain inspectable");
    let replace_session = rename
        .find("*session = updated;")
        .expect("successful rename should replace the authoritative session");
    let invalidate_projection = rename
        .find("this.invalidate_sidebar_projection_cache();")
        .expect("successful rename should invalidate cached sidebar rows");

    assert!(replace_session < invalidate_projection);
}

#[test]
fn session_mutation_completions_release_the_action_lock_before_generation_fencing() {
    let source = crate::app::app_source();
    let generation_fence = "if this.session_generation != generation {";
    let mutation_completions = [
        (
            "    fn rename_session(",
            "\n    fn confirm_delete_session(",
            "session rename",
            "let active = this.session_generation == generation;",
        ),
        (
            "    pub(crate) fn create_composer_terminal(",
            "\n    pub(crate) fn create_preview_terminal(",
            "composer terminal creation",
            generation_fence,
        ),
        (
            "    pub(crate) fn create_preview_terminal(",
            "\n    fn kill_composer_terminal(",
            "preview terminal creation",
            generation_fence,
        ),
        (
            "    fn kill_composer_terminals(",
            "\n    fn switch_composer_terminal_shell(",
            "composer terminal teardown",
            generation_fence,
        ),
        (
            "    fn switch_composer_terminal_shell(",
            "\n    fn prompt_rename_composer_terminal(",
            "terminal shell switch",
            generation_fence,
        ),
        (
            "    fn resolve_permission(",
            "\n    fn elicitation_input_key(",
            "permission resolution",
            generation_fence,
        ),
        (
            "    fn resolve_elicitation(",
            "\n    fn interrupt_session(",
            "elicitation resolution",
            generation_fence,
        ),
        (
            "    fn interrupt_session_with_queue_behavior(",
            "\n    fn continue_session(",
            "session interrupt",
            "this.selected_session_id.as_ref() != Some(&interrupted_session_id)",
        ),
    ];

    for (start, end, label, fence) in mutation_completions {
        let completion = source
            .split_once(start)
            .and_then(|(_, tail)| tail.split_once(end))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{label} completion should remain inspectable"));
        let release = completion
            .find("this.agent_action_pending = false;")
            .unwrap_or_else(|| panic!("{label} must release its action lock"));
        let fence = completion
            .find(fence)
            .unwrap_or_else(|| panic!("{label} must fence active-view updates"));

        assert!(
            release < fence,
            "{label} must release its operation lock even after navigation changes generation"
        );
    }
}

#[test]
fn fork_session_releases_the_action_lock_after_its_runtime_settles() {
    let source = crate::app::app_source();
    let fork = source
        .split_once("    fn fork_session_at(")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_inline_user_message_edit("))
        .map(|(body, _)| body)
        .expect("fork session action should remain inspectable");
    let completion = fork
        .split_once("                let outcome = runner.await;")
        .map(|(_, body)| body)
        .expect("fork completion should remain inspectable");

    let release = completion
        .find("this.agent_action_pending = false;")
        .expect("the fork must release the window-wide action lock");
    let outcome = completion
        .find("match outcome {")
        .expect("the fork completion should branch on its outcome");

    assert!(
        release < outcome,
        "the fork must release its action lock before any outcome branch"
    );
    assert!(
        !completion[..release].contains("announced_session_id"),
        "an announced fork navigates to the new session, so a release fenced to the \
         announcement leaves every composer loading until the app restarts"
    );
}

#[test]
fn session_switch_reuses_cached_timeline_projections_without_deep_clones() {
    let source = crate::app::app_source();
    let view = source
        .split_once("pub struct SessionView {")
        .and_then(|(_, tail)| tail.split_once("\n}"))
        .map(|(body, _)| body)
        .expect("the session view should remain inspectable");
    assert!(view.contains("timeline_row_sizes: Rc<Vec<Size<gpui::Pixels>>>"));
    assert!(view.contains("timeline_measured_turn_layout_signatures"));
    assert!(view.contains("timeline_layout_width: Option<f32>"));
    assert!(view.contains("conversation_turns_cache: Rc<Vec<Rc<TimelineConversationTurn>>>"));
    // The view is complete: nothing a session needs may live outside it, or
    // two panes would share it.
    for field in [
        "timeline: TimelineModel",
        "timeline_scroll: gpui::ListState",
        "timeline_follow: TimelineFollowState",
        "streaming_row_state",
        "runtime_selection",
        "agent_loading",
        "collapsed_timeline_rows",
        "reasoning_expansion",
    ] {
        assert!(view.contains(field), "SessionView is missing {field}");
    }

    // Switching sessions moves the whole view; it never rebuilds one field
    // at a time, so a switch cannot lose or mix any of it.
    let borrow = source
        .split_once("    fn borrow_session_view(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Whether `session_id` already owns a view"))
        .map(|(body, _)| body)
        .expect("borrowing a session view should remain inspectable");
    assert!(borrow.contains("std::mem::replace("));
    assert!(borrow.contains("self.session_views.remove(&key)"));
    assert!(borrow.contains("self.store_session_view(previous_key, previous)"));
    assert!(!borrow.contains("self.timeline.clone()"));
    assert!(!borrow.contains("mem::take(&mut self.timeline)"));

    let release = source
        .split_once("    fn release_session_view(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Applies a newly loaded authoritative timeline")
        })
        .map(|(body, _)| body)
        .expect("releasing a session view should remain inspectable");
    assert!(release.contains("self.borrow_session_view(&primary)"));

    // The geometry of a view that changed shape is re-derived from its own
    // measurements, not from whichever session was borrowed before.
    let geometry = source
        .split_once("    fn refresh_borrowed_view_geometry(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Refetches one session's authoritative timeline")
        })
        .map(|(body, _)| body)
        .expect("view geometry refresh should remain inspectable");
    assert!(geometry.contains("self.timeline_measured_turn_layout_signatures.clear();"));
    assert!(geometry.contains("self.timeline_streaming_shrink_candidates.clear();"));
    assert!(!geometry.contains("self.invalidate_timeline_turn_measurement(&turn_id);"));
    assert!(geometry.contains("self.rebuild_timeline_sizes();"));
    // A pane's own width is not re-judged here: comparing the cached width
    // with itself could never report a change, and the real report arrives
    // from prepaint through `sync_session_view_layout_width`.
    assert!(!geometry.contains("cached_timeline_layout_width"));
    // Only a real layout change may re-derive the row extents: the turns
    // cache key also moves for view-local session state, and re-estimating
    // the whole table there would scroll the restored view. Even a layout
    // change keeps the measured heights as the seed — a restored view
    // routed through character-count estimates bounces on the bottom edge.
    let layout_change = geometry
        .find("let geometry_changed = content_width_changed;")
        .expect("view geometry should separate layout changes from projection changes");
    let retarget = geometry
        .find("self.retarget_timeline_layout_width();")
        .expect("a layout change should retarget the table, not wipe it");
    assert!(layout_change < retarget);
    assert!(
        !geometry.contains("self.invalidate_timeline_layout_measurements();"),
        "a restore must keep the measured heights as the seed the next prepaint corrects"
    );
    assert!(geometry.contains("if geometry_changed || turns_cache_changed {"));
    assert!(geometry.contains("self.timeline_scroll_anchor_pending ="));
    assert!(geometry.contains("!self.timeline_follow.following_bottom"));
    assert!(geometry.contains("self.timeline_follow.has_anchor()"));

    // Selecting a session only moves the view onto it. Judging the turn it
    // was left on is the loader's job, and the loader is addressed as its
    // own range below.
    let selection = source
        .split_once("    fn select_session_with_history(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_timeline_remote("))
        .map(|(body, _)| body)
        .expect("session selection should remain inspectable");
    assert!(selection.contains("self.borrow_session_view(&session_id)"));
    assert!(selection.contains("self.timeline_scroll_anchor_pending = false;"));
    assert!(!selection.contains("latest_timeline_turn_ended_normally"));
    assert!(!selection.contains("cache_auto_continue_turn_status"));

    // The load paths judge the turn with the guarded helper: a page cut to
    // a turn window can end mid-turn, so only a final answer may be cached.
    // Caching a bare `false` there pins an abnormal stop to the settled
    // revision, which is what keeps a queued auto-send from leaving.
    let authoritative_load = source
        .split_once("    fn load_agent_session_timeline(")
        .and_then(|(_, tail)| tail.split_once("\n    fn refresh_selected_agent_timeline("))
        .map(|(body, _)| body)
        .expect("authoritative timeline load should remain inspectable");
    assert!(authoritative_load.contains("authoritative_loaded_turn_status"));
    assert!(authoritative_load.contains("cache_auto_continue_turn_status"));
    assert!(!authoritative_load.contains("latest_timeline_turn_ended_normally"));
    assert!(source.contains("fn authoritative_loaded_turn_status("));
}

/// An older page that reaches back to the leading turn's own message
/// renames that turn, and the anchor has to survive the rename.
///
/// This is the shape a reader hits while scrolling up in a windowed
/// conversation: the window opens inside a turn, so the turn has no user
/// row and its id is derived from its first response item. The page that
/// supplies that missing row rebuilds the turn under a new id, and an
/// anchor keyed only by id stops resolving — which is what left the offset
/// to be clamped and the view to jump.
#[test]
fn anchor_survives_the_leading_turn_being_renamed_by_an_older_page() {
    let session = VibexSessionId::parse("session_anchor").unwrap();
    let item = |sequence: i64, payload: TimelinePayload| TimelineItem {
        id: TimelineItemId::parse(format!("timeline_anchor-{sequence}")).unwrap(),
        session_id: session.clone(),
        sequence,
        timestamp_ms: sequence,
        source: TimelineSource::Agent,
        kind: payload.kind(),
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: vibex_core::TimelinePayloadDepth::Detail,
        payload,
    };
    let user = |sequence: i64| {
        item(
            sequence,
            TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
                text: format!("question {sequence}"),
                ..Default::default()
            }),
        )
    };
    let agent = |sequence: i64| {
        item(
            sequence,
            TimelinePayload::AgentMessage(vibex_core::AgentMessagePayload {
                text: format!("answer {sequence}"),
                is_final: true,
            }),
        )
    };

    // The window before the page: it opens mid-turn, so the leading turn
    // owns no user row and is named after its first response item.
    let window_before: Vec<TimelineItem> = vec![agent(30), agent(31), user(40), agent(41)];
    // The same window after the older page landed: the leading turn's own
    // message is now here, so the projection renames it.
    let window_after: Vec<TimelineItem> = vec![user(10), agent(30), agent(31), user(40), agent(41)];

    let before = timeline_conversation_turns_with_leading_turn_start(
        &window_before,
        None,
        false,
        Default::default(),
        None,
    );
    let after = timeline_conversation_turns_with_leading_turn_start(
        &window_after,
        None,
        false,
        Default::default(),
        None,
    );

    let leading_before = &before[0];
    let leading_after = &after[0];
    assert!(
        leading_before.id.starts_with("turn:continuation:"),
        "a window cut inside a turn names it after its first response item, got {}",
        leading_before.id
    );
    assert!(
        leading_after.id.starts_with("turn:"),
        "the page that supplies the user row renames the turn, got {}",
        leading_after.id
    );
    assert_ne!(
        leading_before.id, leading_after.id,
        "this test only means something while the rename still happens"
    );

    // The anchor recorded against the pre-rename turn must resolve against
    // the post-rename projection, through the sequence range it kept. The
    // exact range is the projection's business — repeated updates fold into
    // one row — so what is asserted is that it still names this turn.
    let span = timeline_turn_anchor_span(leading_before).expect("a turn of rows has a span");
    assert!(
        span.first_sequence >= 10 && span.last_sequence <= 41,
        "the span stays inside the leading turn, got {span:?}"
    );
    assert!(
        !after.iter().any(|turn| turn.id == leading_before.id),
        "the old id really is gone, so resolving by id alone cannot work"
    );
    let resolved = after
        .iter()
        .position(|turn| {
            timeline_turn_anchor_span(turn)
                .is_some_and(|turn| span.overlap(turn.first_sequence, turn.last_sequence) > 0)
        })
        .expect("the recorded range still names the reader's turn");
    assert_eq!(
        &after[resolved].id, &leading_after.id,
        "the renamed turn is the one the span resolves to"
    );

    // A turn that only grew keeps overlapping too, so streaming cannot lose
    // the anchor either.
    assert_eq!(
        span.overlap(30, 999),
        span.last_sequence - span.first_sequence + 1,
        "a turn that grew still covers every sequence the span recorded"
    );
    // Two different turns never score against each other.
    assert_eq!(span.overlap(40, 41), 0);
}

#[test]
fn session_switch_restores_the_anchored_timeline_position() {
    // The anchor helpers are exact inverses while the row table is
    // unchanged, which is what lets a switch back paint the same
    // conversation content in its first frame.
    let row_heights = [100.0, 200.0, 300.0];
    assert_eq!(
        timeline_scroll_anchor_from_offset(&row_heights, 0.0, 16.0),
        Some((0, -16.0))
    );
    assert_eq!(
        timeline_scroll_anchor_from_offset(&row_heights, -200.0, 16.0),
        Some((1, 84.0))
    );
    assert_eq!(
        timeline_scroll_anchor_from_offset(&row_heights, -600.0, 16.0),
        Some((2, 284.0))
    );
    assert_eq!(timeline_scroll_anchor_from_offset(&[], 0.0, 16.0), None);
    for (row_index, offset_in_row) in [(0, -16.0), (1, 84.0), (2, 284.0)] {
        let offset_y =
            timeline_scroll_offset_for_anchor(&row_heights, row_index, offset_in_row, 16.0)
                .expect("a row in the table resolves an offset");
        assert_eq!(
            timeline_scroll_anchor_from_offset(&row_heights, offset_y, 16.0),
            Some((row_index, offset_in_row))
        );
    }
    assert_eq!(
        timeline_scroll_offset_for_anchor(&row_heights, 3, 0.0, 16.0),
        None
    );

    let source = crate::app::app_source();
    let apply = source
        .split_once("    fn apply_pending_timeline_scroll(")
        .and_then(|(_, tail)| tail.split_once("\n    fn timeline_row_heights("))
        .map(|(body, _)| body)
        .expect("pending timeline scroll should remain inspectable");
    assert!(apply.contains("self.scroll_timeline_to_latest();"));
    // An anchor is applied after the row-count sync, not with the bottom
    // scroll: a reset drops the list's anchor, so a restore that ran first
    // was wiped and the reader landed at row zero.
    let anchor = apply
        .split_once("    fn apply_pending_timeline_anchor(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Holds the timeline for a disclosure"))
        .map(|(body, _)| body)
        .expect("the pending anchor should remain inspectable");
    assert!(anchor.contains("self.apply_timeline_scroll_anchor();"));
    let render = source
        .split_once(
            "        // Resolve a pending bottom scroll only after the row extent is rebuilt:",
        )
        .and_then(|(_, tail)| {
            tail.split_once("        self.prefetch_older_timeline_if_needed(cx);")
        })
        .map(|(body, _)| body)
        .expect("the render's scroll resolution should remain inspectable");
    let sync_at = render
        .find("self.sync_timeline_list_rows();")
        .expect("the row count is synced in the render");
    let anchor_at = render
        .find("self.apply_pending_timeline_anchor();")
        .expect("a pending anchor is resolved in the render");
    assert!(
        sync_at < anchor_at,
        "the anchor has to land on the synced table"
    );

    let capture = source
        .split_once("    fn capture_timeline_scroll_anchor(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Put the captured anchor back"))
        .map(|(body, _)| body)
        .expect("timeline anchor capture should remain inspectable");
    assert!(capture.contains("self.timeline_follow.following_bottom"));
    assert!(
        capture.contains("self.timeline_row_sizes.len() != self.conversation_turns_cache.len()")
    );
    assert!(capture.contains("self.timeline_scroll.logical_scroll_top()"));
    assert!(capture.contains(".preserve_anchor_at("));
    assert!(capture.contains("f32::from(offset_in_row)"));
    // An anchor past the last row carries no place of its own: it has to be
    // read as the bottom of that row, or a restore lands a screen above it.
    assert!(capture.contains("top.item_ix > last_row"));
    assert!(capture.contains("(height - viewport).max(px(0.0))"));
    assert!(capture.contains("timeline_turn_anchor_span"));

    // The restore path resolves the turn by id first and falls back to the
    // recorded sequence range, because a page landing above the reader
    // renames the leading turn. Resolving by id alone is the bug that made
    // the view jump when older history arrived.
    let restore = source
        .split_once("    fn apply_timeline_scroll_anchor(")
        .and_then(|(_, tail)| tail.split_once("\n    fn handle_timeline_scroll_wheel("))
        .map(|(body, _)| body)
        .expect("timeline anchor restore should remain inspectable");
    assert!(restore.contains("self.timeline_anchor_row_index()"));
    assert!(!restore.contains(".position(|turn| turn.id == turn_id)"));
    // An anchor the installed window cannot resolve is not left for the
    // virtual list to settle: that clamps the taller window's offset to the
    // newest row, which is the jump this path exists to prevent.
    assert!(restore.contains("self.timeline_follow.has_anchor()"));
    assert!(restore.contains("self.settle_timeline_anchor_on_oldest_row()"));
    assert!(restore.contains("self.timeline_scroll"));
    assert!(
        restore.contains("self.timeline_scroll.scroll_to(gpui::ListOffset {"),
        "the anchor is placed as a row, not mapped back through a pixel offset"
    );
    assert!(restore.contains(".set_offset_from_scrollbar(point(px(0.0), px(0.0)))"));

    let resolve = source
        .split_once("    fn timeline_anchor_row_index(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Put the captured anchor back under the viewport top")
        })
        .map(|(body, _)| body)
        .expect("timeline anchor resolution should remain inspectable");
    assert!(resolve.contains("self.timeline_follow.anchor_row_id.as_deref()"));
    assert!(resolve.contains("self.timeline_follow.anchor_span?"));
    assert!(resolve.contains("span.overlap(turn.first_sequence, turn.last_sequence)"));

    let workbench = source
        .split_once("    fn render_agent_workbench_for(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_controls("))
        .map(|(body, _)| body)
        .expect("agent workbench renderer should remain inspectable");
    let padding = workbench
        .find("self.timeline_list_padding_top_px = f32::from(window.rem_size());")
        .expect("the list's rem-based top padding should be tracked");
    let scroll = workbench
        .find("self.apply_pending_timeline_scroll();")
        .expect("pending scroll work should remain applied");
    assert!(padding < scroll);

    // Both authorities must anchor the reader before their authoritative
    // replacement invalidates the measured extents.
    for (loader, next) in [
        (
            "    fn load_agent_session_timeline(",
            "\n    fn refresh_selected_agent_timeline(",
        ),
        (
            "    fn load_agent_session_timeline_remote(",
            "\n    fn load_agent_session_timeline(",
        ),
    ] {
        let body = source
            .split_once(loader)
            .and_then(|(_, tail)| tail.split_once(next))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{loader} should remain inspectable"));
        assert!(body.contains("this.install_prepared_timeline("));
        let install = include_str!("../../timeline_loading.rs");
        let capture = install
            .find("self.capture_timeline_scroll_anchor();")
            .unwrap();
        let replace = install.find("self.timeline = prepared.timeline;").unwrap();
        assert!(capture < replace);
        assert!(body.contains("this.timeline_scroll_anchor_pending = true;"));
    }

    // The replacement a lagged refetch installs reads the newest window,
    // which is not where a reader who scrolled up is. The read is asked for
    // the turn their anchor names, so the anchor can resolve against the
    // window that replaces theirs instead of being clamped to the newest
    // row.
    let refresh = source
        .split_once("    fn refresh_selected_agent_timeline(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_projection("))
        .map(|(body, _)| body)
        .expect("the timeline refresh should remain inspectable");
    assert!(refresh.contains("self.capture_timeline_scroll_anchor();"));
    assert!(refresh.contains("TimelineWindowRead::contiguous().covering(cover_sequence)"));
    assert!(refresh.contains(".anchor_span"));
}

#[test]
fn composer_terminal_split_state_supports_drag_splitting_moving_resizing_and_pruning() {
    let mut split = ComposerTerminalSplitState::default();
    split.sync_terminals(&["t1".into(), "t2".into(), "t3".into()], Some("t1"));
    assert!(!split.is_split());
    assert_eq!(split.pane_count(), 1);
    assert_eq!(split.focused_active_terminal_id().as_deref(), Some("t1"));

    let main_id = split.first_pane_id();
    // Split t2 to the right of the main pane -> two horizontal panes, both active.
    assert!(split.split_terminal("t2", &main_id, PreviewSplitPosition::Right));
    assert!(split.is_split());
    assert_eq!(split.pane_count(), 2);
    let visible = split.visible_active_terminal_ids();
    assert!(visible.contains("t1"));
    assert!(visible.contains("t2"));
    assert_eq!(split.focused_active_terminal_id().as_deref(), Some("t2"));

    let right_pane_id = split
        .pane_containing_terminal("t2")
        .expect("t2 should belong to the new right pane");
    // Cannot split a single-tab pane with its own sole tab.
    assert!(!split.split_terminal("t2", &right_pane_id, PreviewSplitPosition::Bottom));
    assert_eq!(split.pane_count(), 2);

    // Split t3 below the right pane -> nested vertical split with 3 panes.
    assert!(split.split_terminal("t3", &right_pane_id, PreviewSplitPosition::Bottom));
    assert_eq!(split.pane_count(), 3);
    let visible = split.visible_active_terminal_ids();
    assert_eq!(visible.len(), 3);
    assert!(visible.contains("t1"));
    assert!(visible.contains("t2"));
    assert!(visible.contains("t3"));

    // Resize the root horizontal split and check ratios stay normalized.
    if let ComposerTerminalSplitNode::Split { ref id, .. } = split.root {
        let root_id = id.clone();
        assert!(split.resize_split(&root_id, vec![0.3, 0.7]));
    } else {
        panic!("root should be a split node");
    }

    // Move t3 into the main pane before t1 -> t3's old pane is pruned cleanly.
    assert!(split.move_terminal_relative_in_pane("t3", &main_id, "t1", false));
    assert_eq!(split.pane_count(), 2);
    assert_eq!(
        split.find_pane(&main_id).unwrap().terminal_ids,
        vec!["t3".to_string(), "t1".to_string()]
    );

    // Syncing after killing t2 prunes the right pane and collapses back to single pane.
    split.sync_terminals(&["t3".into(), "t1".into()], None);
    assert!(!split.is_split());
    assert_eq!(split.pane_count(), 1);
    assert_eq!(
        split.ordered_terminal_ids(),
        vec!["t3".to_string(), "t1".to_string()]
    );
}

#[test]
fn composer_terminal_pane_drop_region_resolves_split_and_merge_zones() {
    let bounds = gpui::Bounds::new(
        gpui::point(px(0.0), px(0.0)),
        gpui::size(px(400.0), px(200.0)),
    );

    // Sole tab dragged onto its own pane yields no drop zone.
    assert_eq!(
        composer_terminal_pane_drop_region(
            bounds,
            gpui::point(px(300.0), px(100.0)),
            true,
            1,
            true
        ),
        None
    );

    // Multi-tab pane dragged onto itself resolves all 4 directional split zones without a dead center.
    assert_eq!(
        composer_terminal_pane_drop_region(bounds, gpui::point(px(200.0), px(20.0)), true, 2, true),
        Some(ComposerTerminalPaneDropRegion::Top)
    );
    assert_eq!(
        composer_terminal_pane_drop_region(
            bounds,
            gpui::point(px(200.0), px(180.0)),
            true,
            2,
            true
        ),
        Some(ComposerTerminalPaneDropRegion::Bottom)
    );
    assert_eq!(
        composer_terminal_pane_drop_region(
            bounds,
            gpui::point(px(120.0), px(100.0)),
            true,
            2,
            true
        ),
        Some(ComposerTerminalPaneDropRegion::Left)
    );
    assert_eq!(
        composer_terminal_pane_drop_region(
            bounds,
            gpui::point(px(260.0), px(100.0)),
            true,
            2,
            true
        ),
        Some(ComposerTerminalPaneDropRegion::Right)
    );

    // Dragging from another pane supports both outer split edges and center merge.
    assert_eq!(
        composer_terminal_pane_drop_region(
            bounds,
            gpui::point(px(200.0), px(100.0)),
            false,
            1,
            true
        ),
        Some(ComposerTerminalPaneDropRegion::Content)
    );
    assert_eq!(
        composer_terminal_pane_drop_region(
            bounds,
            gpui::point(px(40.0), px(100.0)),
            false,
            1,
            true
        ),
        Some(ComposerTerminalPaneDropRegion::Left)
    );
    assert_eq!(
        composer_terminal_pane_drop_region(
            bounds,
            gpui::point(px(360.0), px(100.0)),
            false,
            1,
            true
        ),
        Some(ComposerTerminalPaneDropRegion::Right)
    );
    // Pointer outside bounds returns None.
    assert_eq!(
        composer_terminal_pane_drop_region(
            bounds,
            gpui::point(px(450.0), px(100.0)),
            false,
            1,
            true
        ),
        None
    );
}
