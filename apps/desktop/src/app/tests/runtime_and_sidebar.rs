use super::*;

/// The manager's two entry points open the same panel, so they take the
/// same path.
///
/// The popover used to set `runtime_manager_open` by hand while only the
/// keyboard command cleared the note line. Which note a reader saw
/// therefore depended on how they opened the panel, and a stale gap stayed
/// visible through one door and vanished through the other.
#[test]
fn opening_the_runtime_manager_has_one_entry_point() {
    let source = crate::app::app_source();
    // This test names the assignment it rejects, so only the production
    // region of the file is inspected.
    let production = source
        .split_once("\n#[cfg(test)]\nmod tests {")
        .map_or(source, |(head, _)| head);
    assert!(
        !production.contains("this.runtime_manager_open = true;"),
        "the popover must not open the panel behind the command's back"
    );
    let open = source
        .split_once("    fn open_runtime_manager(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Opens the capability panel"))
        .map(|(body, _)| body)
        .expect("the manager's open path should remain inspectable");
    assert!(open.contains("self.runtime_manager_open = true;"));
    assert!(
        open.contains("self.runtime_switch_pending.is_none()"),
        "a switch in flight is progress the panel was opened to watch"
    );
    assert!(open.contains("self.runtime_note = None;"));

    let popover = source
        .split_once("Popover::new(\"runtime-manager-popover\")")
        .and_then(|(_, tail)| tail.split_once(".trigger(trigger)"))
        .map(|(body, _)| body)
        .expect("the manager popover should remain inspectable");
    assert!(popover.contains("this.open_runtime_manager(cx);"));

    let command = source
        .split_once("    fn toggle_runtime_manager(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Opens the manager at its list stage"))
        .map(|(body, _)| body)
        .expect("the manager toggle should remain inspectable");
    assert!(command.contains("self.open_runtime_manager(cx);"));
}

/// The gap sentence carries the count in the reader's language, including
/// the seven languages whose copy is keyed by the English source.
#[test]
fn live_stream_gap_message_is_localized_and_counts_the_events() {
    assert_eq!(
        live_stream_lagged_message(locale::ResolvedLocale::En, 759),
        "Live updates fell behind by 759 events; the latest state was reloaded"
    );
    for locale in [
        locale::ResolvedLocale::ZhCn,
        locale::ResolvedLocale::ZhTw,
        locale::ResolvedLocale::Ja,
    ] {
        let message = live_stream_lagged_message(locale, 759);
        assert!(
            message.contains("759"),
            "{locale:?} must keep the skipped count in the sentence"
        );
        assert!(
            !message.contains("{skipped}"),
            "{locale:?} must fill the placeholder rather than leave it"
        );
    }
    assert!(
        live_stream_lagged_message(locale::ResolvedLocale::ZhCn, 759).contains("759 条"),
        "the Chinese sentence places its own counter after the number"
    );
}

/// A rejected create-session attempt is answered by the notification layer,
/// above the dialog, instead of by a danger box inside the dialog body.
#[test]
fn new_session_failures_use_top_light_notifications_instead_of_a_dialog_banner() {
    let source = crate::app::app_source();
    let presenter = source
        .split_once("    fn present_new_session_error(")
        .and_then(|(_, tail)| tail.split_once("\n    }\n}"))
        .map(|(body, _)| body)
        .expect("new session presenter should remain inspectable");
    assert!(presenter.contains("self.new_session_error.take()"));
    assert!(presenter.contains("hint_notification("));
    assert!(presenter.contains("NotificationType::Error"));
    assert!(presenter.contains("locale::localize_error_message(&error)"));
    assert!(presenter.contains(".id::<NewSessionErrorNotification>()"));
    assert!(presenter.contains(".autohide(true)"));
    assert!(presenter.contains("hint_layer::push("));
    assert!(presenter.contains("Anchor::TopCenter"));

    let render = source
        .split_once("impl Render for VibexWorkbench")
        .and_then(|(_, tail)| tail.split_once("\n}\n\npub fn bind_foundation_keys"))
        .map(|(body, _)| body)
        .expect("workbench renderer should remain inspectable");
    assert!(render.contains("self.present_new_session_error(window, cx);"));

    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("new session panel should remain inspectable");
    assert!(!panel.contains("self.new_session_error"));
}

/// The guardian roams the whole new-session page behind the heading, so
/// nothing that merely carries the copy may take the pointer from it.
///
/// The heading band used to be `occlude`d, which put an invisible
/// full-width hitbox over a wide strip of the guardian's travel: aiming at
/// the boss where it crossed the wordmark or the sentence hit the page's
/// text instead, and the entry only answered once the model had roamed out
/// from under the band. The band is copy, not a control, so it stays
/// transparent to the pointer while the Agent mark inside the sentence
/// keeps its own hit target.
#[test]
fn the_new_session_heading_never_covers_the_roaming_guardian() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session panel should remain inspectable");
    let intro = panel
        .split_once(".id(\"new-session-intro\")")
        .and_then(|(_, tail)| tail.split_once(".child("))
        .map(|(body, _)| body)
        .expect("the heading band should remain inspectable");
    assert!(
        !intro.contains(".occlude()"),
        "an occluding heading band steals the pointer from the guardian behind it"
    );

    // The prompt card still owns its own area: it really is a control
    // surface, so it keeps occluding the guardian there.
    let compose = panel
        .split_once(".id(\"new-session-compose\")")
        .and_then(|(_, tail)| tail.split_once(".child("))
        .map(|(body, _)| body)
        .expect("the composer block should remain inspectable");
    assert!(
        compose.contains(".occlude()"),
        "the composer really is a control surface and still occludes"
    );
}

/// The new-session page leads with the same sentence the phone does, and
/// the Agent the page would start the session with stands inside it.
///
/// The page's mark is its own control — it opens the Agent menu — and the
/// split comes from the shared locale table rather than a second copy here,
/// so the phone, the desktop and the terminal put the mark in the same
/// place. A page with no Agent chosen yet still says the sentence.
#[test]
fn the_new_session_sentence_carries_the_agent_it_would_start_with() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session panel should remain inspectable");
    assert!(
        panel.contains("new_session_slogan_line(self, cx)"),
        "the page's sentence is the line that names the Agent"
    );

    let line = source
        .split_once("fn new_session_slogan_line(")
        .and_then(|(_, tail)| tail.split_once("\nfn "))
        .map(|(body, _)| body)
        .expect("the sentence should remain inspectable");
    assert!(line.contains("locale::shared_locale()"));
    assert!(
        line.contains("new_session_slogan()") && line.contains("new_session_slogan_spoken("),
        "the split and the spoken form are the shared table's, not a second copy"
    );
    assert!(
        line.contains(".agent_snapshot(id)"),
        "the mark follows the Agent the page would actually create with"
    );

    // The mark is the way into the Agent's own menu, and it is a control
    // rather than a picture: a reader who wants another Agent should not
    // have to find the chips below the sentence first.
    let mark = source
        .split_once("fn new_session_agent_mark(")
        .and_then(|(_, tail)| tail.split_once("\nfn startup_loading_wordmark("))
        .map(|(body, _)| body)
        .expect("the sentence's mark should remain inspectable");
    assert!(mark.contains("new-session-agent-mark"));
    assert!(mark.contains("set_new_session_runtime_menu_open(true, window, cx)"));
    assert!(mark.contains("aria_label(label.to_string())"));
}

/// A switch of Agent is drawn as two marks crossing rather than as one
/// picture replaced, and the words around the mark never move.
///
/// The outgoing face keeps the box while the incoming one arrives from
/// above it, so the cut is visible as a change of Agent rather than as a
/// page that reloaded. The box is a fixed mark's size and clips both
/// layers, which is what keeps the sentence's own layout still.
#[test]
fn switching_agent_cross_cuts_the_sentence_mark_in_place() {
    let source = crate::app::app_source();
    let swap = source
        .split_once("fn new_session_agent_mark(")
        .and_then(|(_, tail)| tail.split_once("\nfn startup_loading_wordmark("))
        .map(|(body, _)| body)
        .expect("the sentence's mark should remain inspectable");
    assert!(
        swap.contains("NEW_SESSION_LOGO_SWAP.animation()"),
        "the cut is a motion catalogue timeline, so reduced motion and the \
         measurement knob both reach it"
    );
    assert!(
        swap.contains(".overflow_hidden()"),
        "the pair is clipped to the mark's own box"
    );
    assert!(
        swap.contains("1.0 - progress") && swap.contains("travel * (progress - 1.0)"),
        "the old mark falls away as the new one arrives from above"
    );

    let begin = source
        .split_once("    fn begin_new_session_logo_swap(")
        .and_then(|(_, tail)| tail.split_once("\n    fn agent_snapshot("))
        .map(|(body, _)| body)
        .expect("the switch should remain inspectable");
    assert!(
        begin.contains("previous.filter(|previous| *previous != chosen)"),
        "choosing the Agent already chosen is not a change"
    );
    assert!(
        begin.contains("!self.new_session_open || motion::reduced_motion(cx)"),
        "a page nobody is looking at begins no animation"
    );
    assert!(
        begin.contains("agent_brand_identity(&previous)")
            && begin.contains("agent_brand_identity(&chosen)"),
        "the cut keeps identities, so the same Agent wears the same face"
    );

    // The pair has to stay in the tree for the whole timeline, because
    // `with_animation` schedules frames only while its element is mounted.
    // Consuming it would play one frame and then leave the page on the new
    // mark — the blink this cut exists to replace.
    let slogan = source
        .split_once("fn new_session_slogan_line(")
        .and_then(|(_, tail)| tail.split_once("\nfn "))
        .map(|(body, _)| body)
        .expect("the sentence should remain inspectable");
    assert!(
        !slogan.contains("new_session_logo_swap.take_if"),
        "a consumed cut unmounts its own animation after one frame"
    );
    assert!(
        slogan.contains("this.new_session_logo_swap.clone()"),
        "the cut is drawn from a clone so it stays mounted while it runs"
    );
    assert!(
        slogan.contains("swap.settled()"),
        "the cut is released once the timeline has run, not before it starts"
    );
    assert!(
        slogan.contains("this.new_session_logo_swap = None;"),
        "a page with no Agent lets go of a cut it can no longer draw"
    );

    // Every way into a new Agent begins the cut, the runtime cascade
    // included: it is the page's main switch, and a chip-only cut would
    // leave the menu's own choice blinking.
    for opener in [
        "    fn apply_new_session_agent(",
        "    fn choose_new_session_runtime(",
    ] {
        let switch = source
            .split_once(opener)
            .and_then(|(_, tail)| tail.split_once("\n    fn "))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{opener} should remain inspectable"));
        assert!(
            switch.contains("self.begin_new_session_logo_swap("),
            "{opener} does not begin the sentence's cut"
        );
    }
}

/// The sentence's mark is a picture of the Agent, not a footnote to it: it
/// is set above the type's own size so a square brand mark reads as the
/// line's subject, and the cut that carries a switch has to travel far
/// enough to actually clear the box.
#[test]
fn the_sentence_mark_is_sized_to_the_line_and_travels_out_of_its_box() {
    let source = crate::app::app_source();
    let mark = source
        .split_once("fn new_session_agent_mark(")
        .and_then(|(_, tail)| tail.split_once("\nfn startup_loading_wordmark("))
        .map(|(body, _)| body)
        .expect("the sentence's mark should remain inspectable");
    assert!(
        mark.contains("NEW_SESSION_AGENT_MARK_SIZE"),
        "the mark is drawn at the sentence's own mark size"
    );
    assert!(
        !mark.contains("runtime_agent_icon(&"),
        "the row-sized 16 px icon is not the sentence's mark"
    );
    assert!(
        mark.contains("runtime_agent_icon_sized("),
        "the mark is drawn at the size the page asks for"
    );

    let size = source
        .split_once("const NEW_SESSION_AGENT_MARK_SIZE: f32 =")
        .map(|(_, tail)| tail.split(';').next().unwrap_or_default())
        .expect("the mark's size should be a named constant");
    assert!(
        size.contains("NEW_SESSION_SLOGAN_SIZE"),
        "the mark is derived from the sentence's size, not a second number: {size}"
    );
    let travel = source
        .split_once("const NEW_SESSION_LOGO_SWAP_TRAVEL: f32 =")
        .map(|(_, tail)| tail.split(';').next().unwrap_or_default())
        .expect("the cut's travel should be a named constant");
    assert!(
        travel.contains("NEW_SESSION_AGENT_MARK_SIZE"),
        "a mark that travels less than its own height never leaves its box: {travel}"
    );
}

#[test]
fn settings_operation_results_use_top_light_notifications_instead_of_a_page_banner() {
    let source = crate::app::app_source();
    let presenter = source
        .split_once("    fn present_settings_operation_notice(")
        .and_then(|(_, tail)| tail.split_once("\n    }\n}"))
        .map(|(body, _)| body)
        .expect("settings operation presenter should remain inspectable");
    assert!(presenter.contains("self.settings_operation_notice.take()"));
    assert!(presenter.contains("NotificationType::Success, notice.message"));
    assert!(presenter.contains("NotificationType::Error, notice.message"));
    assert!(presenter.contains("NotificationType::Info, notice.message"));
    assert!(presenter.contains("hint_notification("));
    assert!(presenter.contains(".id::<SettingsOperationNotification>()"));
    assert!(presenter.contains(".autohide(true)"));
    assert!(presenter.contains("hint_layer::push("));
    assert!(presenter.contains("Anchor::TopCenter"));

    let render = source
        .split_once("impl Render for FoundationSettings")
        .and_then(|(_, tail)| tail.split_once("\n}\n\nimpl Render for VibexWorkbench"))
        .map(|(body, _)| body)
        .expect("settings renderer should remain inspectable");
    assert!(!render.contains(".when_some(self.shortcut_note.clone()"));

    let workbench_render = source
        .split_once("impl Render for VibexWorkbench")
        .and_then(|(_, tail)| tail.split_once("\n}\n\npub fn bind_foundation_keys"))
        .map(|(body, _)| body)
        .expect("workbench renderer should remain inspectable");
    assert!(workbench_render.contains("self.present_settings_operation_notice(window, cx);"));
}

#[test]
fn the_shortcut_dialog_keeps_its_rejection_inside_itself() {
    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let dialog = modals_ui
        .split_once("fn render_edit_shortcut_modal(")
        .and_then(|(_, tail)| tail.split_once("fn render_connections_add_ssh_modal("))
        .map(|(body, _)| body)
        .expect("NSH shortcut modal should remain inspectable");
    assert!(dialog.contains("snap.shortcuts.validation_error"));

    let source = crate::app::app_source();
    let snapshot_builder = source
        .split_once("    fn build_settings_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_nsh_host("))
        .map(|(body, _)| body)
        .expect("settings snapshot builder should remain inspectable");
    assert!(snapshot_builder.contains(".shortcut_note"));
    assert!(snapshot_builder.contains("locale::localize_ui_message"));
}

#[test]
fn runtime_preparation_stays_quiet_but_a_waiting_switch_is_cancellable() {
    assert!(!runtime_status_banner_is_visible(
        SessionRuntimeSelectionStatus::Ready
    ));
    assert!(!runtime_status_banner_is_visible(
        SessionRuntimeSelectionStatus::Preparing
    ));
    // A switch waiting for the current work can outlive the work itself;
    // the row — and the cancel button it carries — must stay reachable.
    assert!(runtime_status_banner_is_visible(
        SessionRuntimeSelectionStatus::WaitingForCurrentWork
    ));
    assert!(runtime_status_banner_is_visible(
        SessionRuntimeSelectionStatus::FailedUsingPrevious
    ));

    // A pending turn hides only the transient preparing row. It must not
    // suppress the waiting row, or the cancel affordance disappears in
    // exactly the state that needs it.
    let source = crate::app::app_source();
    let controls = source
        .split_once("    fn render_runtime_controls(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The pane a session Composer"))
        .map(|(body, _)| body)
        .expect("runtime controls should remain inspectable");
    let pending_guard = controls
        .find("if self.agent_turn_pending")
        .expect("a pending turn still gates the busy row");
    let waiting_visible = controls
        .find("state.status == SessionRuntimeSelectionStatus::Preparing")
        .expect("the pending-turn guard must name the transient phase");
    assert!(
        pending_guard < waiting_visible,
        "the guard must be the pending turn around the preparing row only"
    );
    assert!(!controls.contains(
        "SessionRuntimeSelectionStatus::Preparing\n                    | SessionRuntimeSelectionStatus::WaitingForCurrentWork"
    ));
}

#[test]
fn a_failed_switch_banner_shows_the_agents_own_refusal() {
    // The failed row used to print only the product sentence, so an
    // unknown model id, a rejected option and a broken endpoint all read
    // as "configuration unavailable". The banner carries the recorded
    // refusal — and wraps, because a reason truncated to one short line
    // explains nothing.
    let source = crate::app::app_source();
    let controls = source
        .split_once("    fn render_runtime_controls(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The pane a session Composer"))
        .map(|(body, _)| body)
        .expect("runtime controls should remain inspectable");
    assert!(
        controls.contains("and_then(|error| error.detail.as_deref())"),
        "the banner must read the actionable error's detail"
    );
    assert!(
        controls.contains(".text_color(cx.theme().danger)")
            && controls.contains(".whitespace_normal()"),
        "the refusal is drawn in the danger colour and is allowed to wrap"
    );
    assert!(
        !controls.contains(".child(div().truncate().text_xs().font_medium().child(title))"),
        "the failed row may no longer truncate its only explanation"
    );
}

#[test]
fn composer_surfaces_match_the_connected_two_surface_visual_contract() {
    for is_dark in [false, true] {
        let composer = composer_surface_background(is_dark);
        let queue = composer_queue_surface_background(is_dark);
        assert_eq!(composer, theme::semantic_color("composer-surface", is_dark));
        assert_eq!(composer.a, 1.0);
        assert_eq!(queue.a, COMPOSER_EXTENSION_SURFACE_OPACITY);
        assert_eq!(
            queue,
            theme::semantic_color("composer-queue", is_dark)
                .opacity(COMPOSER_EXTENSION_SURFACE_OPACITY)
        );
        assert_ne!(composer, queue);
    }
    assert!(theme::semantic_token("composer-backdrop", true).is_none());
    assert_eq!(
        theme::semantic_token("composer-queue", true).unwrap().hex,
        "#181818"
    );
    assert_eq!(
        theme::semantic_token("composer-surface", true).unwrap().hex,
        "#141414"
    );
    assert_eq!(
        AGENT_CONTENT_NARROW_MAX_WIDTH - COMPOSER_QUEUE_HORIZONTAL_INSET * 2.0,
        728.0
    );
    assert_eq!(COMPOSER_SURFACE_MIN_HEIGHT, 112.0);
    assert_eq!(ACTIVE_COMPOSER_SURFACE_MIN_HEIGHT, 136.0);
    assert_eq!(ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT, 80.0);
    // The full box's floor is the editor's 80px band, the row's 16px
    // insets, the 44px control row and the surface's 2px hairline. The
    // trailing corner keeps one 30px button, shorter than that band.
    assert_eq!(COMPOSER_TRAILING_STACK_HEIGHT, 30.0);
    assert_eq!(COMPOSER_FULL_INPUT_ROW_MIN_HEIGHT, 96.0);
    assert_eq!(COMPOSER_FULL_SURFACE_MIN_HEIGHT, 142.0);
    // The line under the surface keeps its own controls and insets: a
    // caption's row, so its instruments are a size under the bar's own.
    assert_eq!(COMPOSER_FOOTER_CONTROL_SIZE, 22.0);
    assert_eq!(COMPOSER_FOOTER_GAP, 6.0);
    assert_eq!(COMPOSER_FOOTER_TOP_PADDING, 8.0);
    assert_eq!(COMPOSER_FOOTER_MARK_SIZE, 13.0);
    assert_eq!(COMPOSER_FOOTER_GLYPH_SIZE, 14.0);
    // The footer's marks stay under half the bar's controls; a caption
    // that reaches the surface's own size stops being one.
    const { assert!(COMPOSER_FOOTER_GLYPH_SIZE < COMPOSER_SLIM_ROW_CONTROL_SIZE / 2.0) };
    const {
        assert!(
            COMPOSER_FOOTER_CONTROL_SIZE < COMPOSER_SLIM_ROW_CONTROL_SIZE,
            "the footer's instruments stay quieter than the bar's controls"
        );
    }
    assert_eq!(COMPOSER_QUEUE_HEADER_HEIGHT, 36.0);
    assert_eq!(COMPOSER_QUEUE_ROW_HEIGHT, 28.0);
    assert_eq!(COMPOSER_SURFACE_RADIUS, 20.0);
    // The one-line bar is a pill: its radius is larger than half its
    // height, so both ends close into full semicircles.
    assert_eq!(COMPOSER_SLIM_SURFACE_RADIUS, 24.0);
    // The bar is the tallest control on its row plus the row's own inset
    // and the surface's hairline.
    assert_eq!(COMPOSER_SLIM_ROW_CONTROL_SIZE, 30.0);
    assert_eq!(COMPOSER_SLIM_PRIMARY_ACTION_SIZE, 32.0);
    assert_eq!(COMPOSER_SLIM_ROW_VERTICAL_PADDING, 7.0);
    assert_eq!(COMPOSER_SLIM_SURFACE_HEIGHT, 48.0);
    // The bar's height is its row, its inset and its hairline, so the
    // three have to agree or the pill's ends stop meeting the text.
    assert_eq!(
        COMPOSER_SLIM_SURFACE_HEIGHT,
        2.0 * COMPOSER_SLIM_ROW_VERTICAL_PADDING
            + COMPOSER_SLIM_PRIMARY_ACTION_SIZE
            + COMPOSER_SURFACE_HAIRLINE,
        "the bar's height is its row, its inset and its hairline"
    );
    const {
        assert!(
            COMPOSER_SLIM_SURFACE_RADIUS >= COMPOSER_SLIM_SURFACE_HEIGHT / 2.0,
            "the bar's ends have to close into semicircles"
        )
    };

    let source = crate::app::app_source();
    let input_setup = source
        .split_once("        let composer_input =")
        .and_then(|(_, tail)| tail.split_once("\n        let new_session_input ="))
        .map(|(body, _)| body)
        .expect("composer input setup should remain inspectable");
    assert!(
        input_setup.contains(".auto_grow(1, 8)"),
        "an empty draft asks for one row; the surface decides how tall it is"
    );

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert!(composer.contains(".bg(composer_background)"));
    assert!(!composer.contains(".bg(cx.theme().background)"));
    assert!(composer.contains("session_content_max_width"));
    assert!(!composer.contains("COMPOSER_MAX_WIDTH"));
    assert!(composer.contains("toggle-composer-expanded"));
    assert!(composer.contains("this.h_auto().flex_1().min_h(px(240.0))"));
    assert!(composer.contains("this.flex_1().min_h_0()"));
    assert!(composer.contains("ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT"));
    // The full box reserves the trailing column's height for its input and
    // stretches the editor across the whole band, so the space under a
    // short draft is input rather than padding.
    assert!(composer.contains("COMPOSER_FULL_INPUT_ROW_MIN_HEIGHT"));
    // Every non-slim density fills its reserved band with the editor, so
    // the text starts at the top and the band belongs to the input.
    assert!(composer.contains(".when(!composer_is_slim, |this| this.h_full())"));
    // Both densities are drawn by the same renderer, chosen from the draft,
    // and the surface's height glides to the height the content asks for.
    assert!(composer.contains("let composer_density = composer_density("));
    // The density reads the draft at the one-line bar's own input width,
    // never at the live input's: the two densities give the input
    // different widths, and a decision that reads its own layout's answer
    // oscillates at the wrap boundary.
    assert!(composer.contains("let composer_density_rows = composer_draft_wrapped_rows("));
    assert!(composer.contains("let composer_slim_width = composer_slim_input_width("));
    assert!(composer.contains("composer_density_rows.max(predicted_placeholder_slim_rows),"));
    assert!(composer.contains("COMPOSER_SLIM_SURFACE_HEIGHT"));
    assert!(composer.contains("COMPOSER_SLIM_TEXT_AREA_MIN_HEIGHT"));
    assert!(composer.contains("let composer_surface_target = composer_surface_height("));
    assert!(composer.contains("motion::resolve_height("));
    assert!(composer.contains(".h(px(composer_surface_height_now))"));
    assert!(composer.contains(".rounded(px(composer_surface_radius))"));
    assert!(composer.contains(".when(self.composer_expanded, |this| this.pt_4())"));
    let fullscreen_button = composer
        .find("toggle-composer-expanded")
        .expect("composer fullscreen control should remain present");
    // The full box seats its one remaining surface control — expand — in
    // the trailing corner; the control row stays under the text. The
    // clock, the terminal and the usage ring live on the footer instead.
    let control_row = composer
        .find("id(\"composer-runtime-controls-left\")")
        .expect("the control row should remain inspectable");
    assert!(fullscreen_button < control_row);
    assert!(!composer.contains("render_message_schedule_button_sized("));
    assert!(!composer.contains("render_composer_terminal_menu("));
    assert!(!composer.contains("open-session-usage"));
    assert!(composer.contains(".when(!composer_is_slim, |this| {"));
    assert!(composer.contains(".pb_1()"));
    assert!(composer.contains("else if composer_extension_visible {"));
    assert!(composer.contains("px(-2.0)"));
    assert!(composer.contains(".blur_radius(px(6.0))"));
    assert!(composer.contains(".px(px(COMPOSER_QUEUE_HORIZONTAL_INSET))"));
    let plan_position = composer
        .find(".when_some(composer_plan, |this, plan|")
        .expect("the active plan should render above the composer");
    let queue_position = composer
        .find(".when_some(composer_queue, |this, queue|")
        .expect("the queued messages should remain attached to the composer");
    assert!(plan_position < queue_position);
    let goal_position = composer
        .find(".when_some(composer_goal, |this, goal|")
        .expect("the active goal should render below the queued messages");
    assert!(queue_position < goal_position);
    let generation_status_position = composer
        .find(".when_some(generation_status, |this, status|")
        .expect("the live generation status should remain attached to the composer");
    assert!(generation_status_position < plan_position);
    assert!(source.contains("agent-generation-status"));
    assert!(source.contains("when(tool_count > 0"));
    assert!(source.contains("when(added_lines > 0 || removed_lines > 0"));
    assert!(source.contains("agent_generation_compaction_count"));
    assert!(source.contains("when_some(tokens_per_second"));
    // The rate is redrawn every second, so its cell must keep one width:
    // a fixed minimum the number is right-aligned inside, with tabular
    // figures so a digit change cannot change the advance either.
    assert!(source.contains(".min_w(AGENT_GENERATION_SPEED_WIDTH)"));
    assert!(source.contains(".text_right()"));
    assert!(source.contains("font_features(tabular_numerals())"));

    let plan = source
        .split_once("    fn render_composer_plan(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_queue("))
        .map(|(body, _)| body)
        .expect("composer plan renderer should remain inspectable");
    assert!(plan.contains("current_agent_plan(&self.timeline.items)"));
    assert!(plan.contains("ProgressCircle::new"));
    assert!(plan.contains("Tooltip::element"));
    assert!(plan.contains("let complete = plan.is_complete()"));
    assert!(plan.contains("IconName::CircleCheck"));
    assert!(!plan.contains("with_animation"));
    assert!(!plan.contains("if plan.is_complete()"));
    assert!(plan.contains("toggle-composer-plan-expanded"));
    assert!(plan.contains("dismiss-composer-plan"));
    assert!(plan.contains("tooltip_show_delay(COMPOSER_PLAN_TOOLTIP_DELAY)"));
    assert!(plan.contains("COMPOSER_PLAN_EXPANDED_MAX_HEIGHT"));

    let goal = source
        .split_once("    fn render_composer_goal_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_plan("))
        .map(|(body, _)| body)
        .expect("composer goal renderer should remain inspectable");
    assert!(goal.contains("current_active_goal(&self.timeline.items)"));
    assert!(goal.contains("composer-goal-edit"));
    assert!(goal.contains("composer-goal-pause"));
    assert!(goal.contains("composer-goal-resume"));
    assert!(goal.contains("composer-goal-clear"));
    // Editing happens in the bar itself: the pencil opens the inline
    // editor and saving issues a goal control, never a composer draft.
    assert!(goal.contains("begin_composer_goal_edit"));
    assert!(goal.contains("composer-goal-editor"));
    assert!(goal.contains("save-composer-goal-edit"));
    assert!(!goal.contains("/goal edit"));
    assert!(!goal.contains("apply_composer_history_text"));
    let goal_editor = source
        .split_once("    fn save_composer_goal_edit(")
        .and_then(|(_, tail)| tail.split_once("\n    fn save_composer_queue_edit("))
        .map(|(body, _)| body)
        .expect("goal editor save path should remain inspectable");
    assert!(goal_editor.contains("GoalAction::Set"));
    assert!(goal_editor.contains("GoalAction::Edit"));
    assert!(goal_editor.contains("control_session_goal(action, Some(objective), cx)"));
    // A `/goal` prompt wears its badge on the bubble's lower edge, in the
    // same reaction region as a queued delivery — never inline in the body.
    assert!(source.contains("render_user_message_goal_button"));
    assert!(source.contains("goal-message-badge:"));
    assert!(source.contains("render_user_message_edge_reactions"));
    // The goal row is the last row of the queued-message surface, so the
    // two extension bars share one silhouette.
    assert!(source.contains(
        "fn render_composer_queue(\n        &mut self,\n        goal_row: Option<AnyElement>,"
    ));
    assert!(source.contains(".child(goal_row)"));

    let plan_details = source
        .split_once("fn render_composer_plan_details(")
        .and_then(|(_, tail)| tail.split_once("\nfn partition_terminal_sessions("))
        .map(|(body, _)| body)
        .expect("shared composer plan details should remain inspectable");
    assert!(plan_details.contains("composer_plan_step_status_label"));
    assert!(plan_details.contains("PlanStepStatus::Pending"));
    assert!(plan_details.contains("PlanStepStatus::Running"));
    assert!(plan_details.contains("PlanStepStatus::Completed"));
    assert!(plan_details.contains("PlanStepStatus::Failed"));

    let queue = source
        .split_once("    fn render_composer_queue(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer("))
        .map(|(body, _)| body)
        .expect("composer queue renderer should remain inspectable");
    assert!(queue.contains(".bg(composer_queue_surface_background("));
    assert!(queue.contains("composer-queue-header"));
    assert!(queue.contains("COMPOSER_QUEUE_HEADER_HEIGHT"));
    assert!(queue.contains("toggle-composer-queue-send-mode"));
    assert!(queue.contains("clear-composer-queue"));
    assert!(queue.contains("IconName::Inbox"));
    assert!(queue.contains("IconName::Play"));
    assert!(!queue.contains("message_count"));
    assert!(!queue.contains("if paused {"));
    assert!(queue.contains(".min_h(px(COMPOSER_QUEUE_ROW_HEIGHT))"));
    assert!(queue.contains("COMPOSER_QUEUE_EDIT_ROW_HEIGHT"));
    assert!(queue.contains(".rounded_tl(px(COMPOSER_SURFACE_RADIUS))"));
    assert!(queue.contains(".rounded_tr(px(COMPOSER_SURFACE_RADIUS))"));
    assert!(queue.contains(".border_b_0()"));
    assert!(queue.contains(".border_b_1()"));
}

#[test]
fn composer_queue_previews_clamp_message_text_to_three_lines_outside_edit_mode() {
    let source = crate::app::app_source();
    let preview = source
        .split_once("    fn render_composer_queue_inline_content(")
        .and_then(|(_, tail)| tail.split_once("\n    fn delete_composer_queue_message("))
        .map(|(body, _)| body)
        .expect("queued message preview renderer should remain inspectable");
    assert!(preview.contains(".max_h(px(COMPOSER_QUEUE_PREVIEW_MAX_HEIGHT))"));
    assert!(preview.contains(".overflow_hidden()"));
    assert!(preview.contains(".overflow_y_scroll()"));
    assert!(preview.contains("composer-queue-content-"));
    // The clamp only guards the non-editing preview; editing keeps the
    // multi-line input.
    assert!(!preview.contains("COMPOSER_QUEUE_EDIT_ROW_HEIGHT"));

    assert_eq!(COMPOSER_QUEUE_PREVIEW_MAX_LINES, 3);
    assert_eq!(COMPOSER_QUEUE_PREVIEW_MAX_HEIGHT, 63.0);
}

#[test]
fn composer_queue_inline_document_keeps_attachments_and_tokens_in_one_flow() {
    let prefix = "另外最近的 commit 我也优化了 Agent UI 的渲染，在普通项目会话中很好用，但在 Bot 会话中会出现：";
    let suffix = "这种没渲染的情况，帮我支持下 Bot 会话的 Agent UI 优化渲染的适配";
    let text = format!("{prefix} {suffix}");
    let offset = prefix.encode_utf16().count() as u32;
    let image = MessageAttachment {
        label: "粘贴的图片.png".to_string(),
        mime_type: Some("image/png".to_string()),
        uri: Some("/tmp/pasted.png".to_string()),
        inline_text_offset: Some(offset),
    };

    let source = super::timeline_surface_state::composer_queue_inline_document(
        &text,
        std::slice::from_ref(&image),
        &[],
        &[],
        locale::ResolvedLocale::ZhCn,
    );
    assert!(
        source.contains("会出现： [粘贴的图片\\.png](vibex-queue-attachment:0) 这种没渲染的情况"),
        "inline image chip should stay in one continuous text flow: {source}"
    );
    assert!(!source.contains('\n'));

    // Mentions and literal Markdown syntax stay faithful to the composer:
    // `@file` and explicit mentions become `vibex-token://` links while `#`
    // and `*` are escaped and read literally.
    let mention = VibexUseMention::session(
        &VibexSessionId::parse("session_lead").unwrap(),
        Some("@Lead"),
    );
    let rich_source = super::timeline_surface_state::composer_queue_inline_document(
        "Ask @Lead about @src/main.rs\n# keep *literal* `ticks`",
        &[],
        &[mention],
        &[],
        locale::ResolvedLocale::En,
    );
    assert!(
        rich_source.contains("vibex-token://session"),
        "mentions should annotate as inline tokens: {rich_source}"
    );
    assert!(
        rich_source.contains("vibex-token://file"),
        "file references should annotate as inline tokens: {rich_source}"
    );
    assert!(
        rich_source.contains("  \n\\# keep \\*literal\\* \\`ticks\\`"),
        "newlines stay hard breaks and literal Markdown punctuation stays escaped: {rich_source}"
    );
}

#[gpui::test]
fn composer_queue_inline_content_flows_chip_inline_without_clipping(cx: &mut TestAppContext) {
    struct QueuePreviewProbe {
        workbench: Entity<VibexWorkbench>,
        width: f32,
        text: String,
        attachments: Vec<MessageAttachment>,
        measured_height: Rc<Cell<f32>>,
    }

    impl Render for QueuePreviewProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let content = self.workbench.update(cx, |this, cx| {
                this.render_composer_queue_inline_content(
                    42,
                    &self.text,
                    &self.attachments,
                    &[],
                    cx,
                )
            });
            let measured_height = self.measured_height.clone();
            div()
                .w(px(self.width))
                .on_prepaint(move |bounds, _, _| {
                    measured_height.set(f32::from(bounds.size.height));
                })
                .child(content)
        }
    }

    cx.update(gpui_component::init);
    let measure = |cx: &mut TestAppContext,
                   width: f32,
                   text: String,
                   attachments: Vec<MessageAttachment>|
     -> f32 {
        let measured = Rc::new(Cell::new(0.0));
        let measured_for_view = measured.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            let workbench = cx.new(|cx| {
                VibexWorkbench::with_initial_state(
                    None,
                    DesktopUiStateV1::default(),
                    None,
                    window,
                    cx,
                )
            });
            let probe = cx.new(|_| QueuePreviewProbe {
                workbench,
                width,
                text,
                attachments,
                measured_height: measured_for_view,
            });
            gpui_component::Root::new(probe, window, cx)
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        measured.get()
    };

    // 1. A single line with an inline image chip stays strictly within one
    //    21px line height (the old 24px flex-wrap chip inflated every line).
    let single_prefix = "Look at";
    let single_img = MessageAttachment {
        label: "shot.png".to_string(),
        mime_type: Some("image/png".to_string()),
        uri: None,
        inline_text_offset: Some(single_prefix.encode_utf16().count() as u32),
    };
    let single_height = measure(
        cx,
        520.0,
        format!("{single_prefix} please"),
        vec![single_img],
    );
    assert!(
        (single_height - COMPOSER_QUEUE_PREVIEW_LINE_HEIGHT).abs() <= 1.0,
        "single-line queue preview with inline chip should match one 21px line, got {single_height}"
    );

    // 2. When the prefix before a chip wraps onto line 2 with plenty of space
    //    left on line 2, the chip flows inline on line 2 instead of being
    //    pushed to line 3.
    let wrapped_prefix =
        "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho:";
    let wrapped_img = MessageAttachment {
        label: "shot.png".to_string(),
        mime_type: Some("image/png".to_string()),
        uri: None,
        inline_text_offset: Some(wrapped_prefix.encode_utf16().count() as u32),
    };
    let wrapped_height = measure(cx, 460.0, format!("{wrapped_prefix} ok"), vec![wrapped_img]);
    assert!(
        wrapped_height > COMPOSER_QUEUE_PREVIEW_LINE_HEIGHT + 1.0
            && wrapped_height <= COMPOSER_QUEUE_PREVIEW_LINE_HEIGHT * 2.0 + 1.0,
        "wrapped prefix + inline chip + short tail should fit on 2 lines (<= 43px), got {wrapped_height}"
    );

    // 3. Long drafts clamp cleanly to the 3-line (63px) scroll viewport.
    let long_text = "line one\nline two\nline three\nline four\nline five".to_string();
    let clamped_height = measure(cx, 460.0, long_text, Vec::new());
    assert!(
        (clamped_height - COMPOSER_QUEUE_PREVIEW_MAX_HEIGHT).abs() <= 1.0,
        "long queue preview should clamp to 63px, got {clamped_height}"
    );
}

#[test]
fn expanded_composer_enter_inserts_a_newline_and_send_stays_button_driven() {
    let source = crate::app::app_source();
    let subscriptions = source
        .split_once("fn subscribe_composer_input(")
        .and_then(|(_, tail)| tail.split_once("InputEvent::Focus =>"))
        .map(|(body, _)| body)
        .expect("input subscriptions should remain inspectable");
    assert!(subscriptions.contains("this.handle_composer_enter(window, cx)"));

    let enter_handler = source
        .split_once("    fn handle_composer_enter(")
        .and_then(|(_, tail)| tail.split_once("\n    fn submit_composer("))
        .map(|(body, _)| body)
        .expect("composer enter handling should remain inspectable");
    assert!(enter_handler.contains("if !self.composer_expanded"));
    assert!(enter_handler.contains("self.submit_composer(window, cx)"));
    assert!(enter_handler.contains("input.replace(\"\\n\", window, cx)"));

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert!(composer.contains("Button::new(\"send-agent-message\")"));
    assert!(composer.contains("this.submit_composer(window, cx)"));
}

#[test]
fn composer_attachment_picker_accepts_files_and_has_one_entry_per_composer() {
    let source = crate::app::app_source();
    let picker = source
        .split_once("    fn choose_composer_attachments(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_attachment_save_copy("))
        .map(|(body, _)| body)
        .expect("composer attachment picker should remain inspectable");
    assert!(picker.contains("Attach files"));
    assert!(picker.contains(".pick_files()"));
    assert!(!picker.contains(".add_filter("));

    let new_session = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session composer should remain inspectable");
    assert_eq!(
        new_session
            .matches("\"new-session-choose-attachments\"")
            .count(),
        1
    );
    assert!(!new_session.contains("new-session-attach-image"));
    let attachment = new_session
        .find("new-session-choose-attachments")
        .expect("new-session attachment control should be present");
    let other_runtime_controls = new_session
        .find("children(runtime_controls_other)")
        .expect("new-session secondary runtime controls should stay beside attachments");
    let cascade_runtime_controls = new_session
        .find("new-session-runtime-controls-cascade")
        .expect("new-session cascade should stay beside the submit control");
    let submit = new_session
        .find("new-session-submit")
        .expect("new-session submit control should be present");
    assert!(attachment < other_runtime_controls);
    assert!(other_runtime_controls < cascade_runtime_controls);
    assert!(cascade_runtime_controls < submit);
    let new_session_effort = new_session
        .find("strings.reasoning_depth")
        .expect("new-session reasoning control should be rendered");
    let new_session_mode = new_session
        .find("strings.conversation_mode")
        .expect("new-session mode control should be rendered");
    let new_session_feature = new_session
        .find("render_runtime_feature(")
        .expect("new-session feature controls should be rendered");
    assert!(new_session_effort < new_session_mode);
    assert!(new_session_mode < new_session_feature);

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("session composer should remain inspectable");
    // Both densities render the attachment control once — on the slim
    // row, or on the full box's control row — and the schedule, the
    // terminal and the usage ring are not surface controls any more.
    assert_eq!(composer.matches("choose-composer-attachments").count(), 2);
    assert!(!composer.contains("choose-composer-images"));
    assert!(composer.contains("composer-runtime-controls-right"));
    assert!(composer.contains(".children(runtime_controls_cascade.take())"));
    assert!(composer.contains("children(runtime_controls_other)"));
    // Built at runtime so this test does not match its own text.
    let retired_menu = format!("render_composer_{}(", "more_menu");
    assert!(!composer.contains(&retired_menu));

    let slim_attach = composer
        .find("Button::new(\"choose-composer-attachments\")")
        .expect("the slim row should seat attach");
    let slim_expand = composer
        .find("Button::new(\"toggle-composer-expanded\")")
        .expect("the slim row should seat expand");
    let slim_cascade = composer
        .find(".children(runtime_controls_cascade.take())")
        .expect("the slim bar should seat the run-configuration control");
    let submit = composer
        .find(".children(primary_action.take())")
        .expect("composer submit control should remain present");
    // The slim row reads left to right: attach, expand, run configuration,
    // send — the input takes everything else.
    assert!(slim_attach < slim_expand);
    assert!(slim_expand < slim_cascade);
    assert!(slim_cascade < submit);
    let other_runtime_controls = composer
        .find("children(runtime_controls_other)")
        .expect("composer secondary runtime controls should stay beside attachments");
    let cascade_runtime_controls = composer
        .find("composer-runtime-controls-right")
        .expect("composer cascade should stay beside the submit control");
    assert!(other_runtime_controls < cascade_runtime_controls);
    // Thinking depth, conversation mode and the feature toggles are no
    // longer chips on the composer: the cascade's docked options column
    // owns them, so one panel carries the whole run configuration.
    assert!(!composer.contains("Thinking depth"));
    assert!(!composer.contains("Conversation mode"));
    assert!(!composer.contains("render_runtime_feature("));
    assert!(composer.contains("render_composer_runtime_cascade("));
    let options = source
        .split_once("    fn render_composer_runtime_options(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_terminal_menu("))
        .map(|(body, _)| body)
        .expect("the docked options column should remain inspectable");
    let options_effort = options
        .find("Thinking depth")
        .expect("the options column should own the reasoning levels");
    let options_mode = options
        .find("Conversation mode")
        .expect("the options column should own the conversation modes");
    let options_feature = options
        .find("SessionRuntimeFeatureKind::Toggle")
        .expect("the options column should own the feature toggles");
    assert!(options_effort < options_mode);
    assert!(options_mode < options_feature);
    assert!(options.contains("choose_runtime_selection("));
    assert!(options.contains("set_runtime_feature_value("));
    assert!(options.contains("prompt_runtime_feature_value("));
    // Each section wears the icon its chip carried on the composer, in
    // the same chart hue: brain for thinking depth, shield for the
    // conversation mode, zap for the feature rows.
    // The section titles are sized to read as tall as the 16px icon
    // beside them, not as a caption below the rows they group.
    assert!(options.contains("type_scale::menu_section_title()"));
    assert!(options.contains("effort_heading_icon()"));
    assert!(options.contains("mode_heading_icon()"));
    assert!(options.contains("icons/vibex/brain.svg"));
    assert!(options.contains("icons/vibex/shield-alert.svg"));
    assert!(options.contains("icons/vibex/zap.svg"));
    assert!(options.contains(r#"theme::semantic_color("chart-3", is_dark)"#));
    assert!(options.contains(r#"theme::semantic_color("chart-4", is_dark)"#));
    assert!(options.contains(r#"theme::semantic_color("chart-5", is_dark)"#));
}

/// The fullscreen composer is an input box, not just a taller surface: the
/// whole box stays editable. The textarea used to keep the `auto_grow(2, 8)`
/// row cap after expanding, so a long draft stayed clipped to roughly eight
/// rows while the rest of the surface was dead space.
#[gpui::test]
fn expanded_composer_keeps_the_whole_surface_editable(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    const DRAFT_LINES: usize = 20;
    let mut measured = Vec::new();
    for expanded in [false, true] {
        let surface_height = Rc::new(Cell::new(0.0));
        let input_row_height = Rc::new(Cell::new(0.0));
        let input_slot_height = Rc::new(Cell::new(0.0));
        let input_slot = Rc::new(RefCell::new(None));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8));
            *input_slot.borrow_mut() = Some(input.clone());
            ComposerFullscreenLayoutProbe {
                input,
                expanded,
                surface_height: surface_height.clone(),
                input_row_height: input_row_height.clone(),
                input_slot_height: input_slot_height.clone(),
            }
        });
        let input = input_slot
            .borrow()
            .clone()
            .expect("composer probe should own its textarea state");
        cx.update(|window, cx| {
            input.update(cx, |input, cx| {
                input.replace(
                    (0..DRAFT_LINES)
                        .map(|line| format!("draft line {line}"))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    window,
                    cx,
                );
            });
            for _ in 0..2 {
                window.simulate_next_frame(cx);
                let _ = window.draw(cx);
            }
        });
        let visible_rows = input.read_with(cx, |input, _| input.visible_row_range());
        let visible_rows = visible_rows
            .map(|rows| rows.len())
            .expect("the composer textarea should report its laid-out rows");
        measured.push((
            surface_height.get(),
            input_row_height.get(),
            input_slot_height.get(),
            visible_rows,
        ));
    }

    let (collapsed_surface, _, collapsed_slot, collapsed_rows) = measured[0];
    let (expanded_surface, _, expanded_slot, expanded_rows) = measured[1];
    assert!(
        expanded_surface > collapsed_surface * 3.0,
        "the expanded composer should fill the workbench: collapsed {collapsed_surface}, expanded {expanded_surface}"
    );
    assert!(
        collapsed_rows < DRAFT_LINES,
        "the collapsed composer keeps its auto-grow row cap: {collapsed_rows} of {DRAFT_LINES} rows"
    );
    assert!(
        expanded_rows >= DRAFT_LINES,
        "the expanded composer should lay out every draft row: {expanded_rows} of {DRAFT_LINES} rows"
    );
    assert!(
        expanded_slot > collapsed_slot * 3.0,
        "the input slot should grow with the fullscreen surface: collapsed {collapsed_slot}, expanded {expanded_slot}"
    );

    let composer = crate::app::app_source()
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    // The probe only proves the height chain works; the composer itself has
    // to opt into it, so guard the two expanded-only hooks in its source.
    assert!(composer.contains("this.self_stretch()"));
    assert!(composer.contains("this.h_full()"));
}

/// The full box's input row stretches to its reserved band, and the editor
/// fills it: the space under a short draft is input, not padding.
#[gpui::test]
fn full_composer_input_fills_its_reserved_band(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let surface_height = Rc::new(Cell::new(0.0));
    let input_row_height = Rc::new(Cell::new(0.0));
    let input_slot_height = Rc::new(Cell::new(0.0));
    let slot_origin = Rc::new(Cell::new(0.0));
    let control_row_height = Rc::new(Cell::new(0.0));
    let input_slot: Rc<RefCell<Option<Entity<TextareaState>>>> = Rc::new(RefCell::new(None));
    let stored = input_slot.clone();
    let probe_surface = surface_height.clone();
    let probe_row = input_row_height.clone();
    let probe_slot = input_slot_height.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8));
        *stored.borrow_mut() = Some(input.clone());
        ComposerFullBoxLayoutProbe {
            input,
            surface_height: probe_surface,
            input_row_height: probe_row,
            input_slot_height: probe_slot,
            slot_origin: slot_origin.clone(),
            control_row_height: control_row_height.clone(),
        }
    });
    let input = input_slot
        .borrow()
        .clone()
        .expect("the probe owns its input");
    cx.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.set_value("one line\nand a second", window, cx)
        });
        for _ in 0..2 {
            window.simulate_next_frame(cx);
            let _ = window.draw(cx);
        }
    });
    let surface = surface_height.get();
    let row = input_row_height.get();
    let slot = input_slot_height.get();
    let control = control_row_height.get();
    let (caret_from_slot_top, input_height, line_height) = input.read_with(cx, |input, _| {
        let geom = input.prepaint_caret_geometry().expect("caret geometry");
        (
            f32::from(geom.cursor_bounds().origin.y) - slot_origin.get(),
            f32::from(geom.input_bounds().size.height),
            f32::from(geom.line_height()),
        )
    });
    assert!(
        (row - COMPOSER_FULL_INPUT_ROW_MIN_HEIGHT).abs() <= 0.5,
        "the input row should stretch to its band: {row}"
    );
    assert!(
        (slot - ACTIVE_COMPOSER_TEXT_AREA_MIN_HEIGHT).abs() <= 0.5,
        "the input slot should be the editor's band: {slot}"
    );
    // The text sits at the top of the band, within one line advance of its
    // first row, and the editor covers the band instead of shrinking to
    // its two rows and floating in the middle of it.
    assert!(
        caret_from_slot_top <= line_height,
        "the first line should start at the band's top: {caret_from_slot_top} with line height {line_height}"
    );
    assert!(
        input_height >= slot - COMPOSER_INPUT_VERTICAL_PADDING,
        "the editor should fill the band: {input_height} of {slot}"
    );
    assert!(
        (control - COMPOSER_FULL_CONTROL_ROW_HEIGHT).abs() <= 0.5,
        "the control row keeps its own height: {control}"
    );
    // The prepaint bounds are the surface's content box; the border is
    // outside them. What matters is that the rows fill that box exactly,
    // and that the box is the floor the editor's band asks for.
    assert!(
        (surface + COMPOSER_SURFACE_HAIRLINE - COMPOSER_FULL_SURFACE_MIN_HEIGHT).abs() <= 0.5,
        "the surface should ask for the column's floor: surface {surface}"
    );
    assert!(
        (row + control - surface).abs() <= 0.5,
        "the rows should fill the surface: row {row} control {control} surface {surface}"
    );
}

#[gpui::test]
fn composer_paste_reveals_the_cursor_after_updated_text_is_laid_out(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let input_slot = Rc::new(RefCell::new(None));
    let input_slot_for_view = input_slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8));
        *input_slot_for_view.borrow_mut() = Some(input.clone());
        let probe = cx.new(|_| ComposerPasteScrollProbe { input });
        gpui_component::Root::new(probe, window, cx)
    });
    let input = input_slot
        .borrow()
        .clone()
        .expect("composer input should be created with the root view");

    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let pasted_text = (0..80)
        .map(|line| format!("pasted line {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    cx.update(|window, cx| {
        // Capture handlers run before the native Input paste action.
        reveal_composer_cursor_after_layout(input.clone(), window);
        input.update(cx, |input, cx| input.replace(pasted_text, window, cx));
    });

    for _ in 0..2 {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            let _ = window.draw(cx);
        });
    }

    input.read_with(cx, |input, _| {
        let cursor = input.cursor();
        assert!(input.scroll_offset().y < px(0.0));
        assert!(
            input.range_to_bounds(&(cursor..cursor)).is_some(),
            "the pasted-text cursor should be inside the laid-out viewport"
        );
    });
}

/// A marker pasted onto a row clipped by the viewport keeps its chip.
///
/// This is the shape of the reported failure: the textarea paints the marker
/// text for a row that is only partly on screen, so if the overlay drops the
/// chip for that row the user reads the raw `attachment_…_vbx` marker. The
/// chip has to exist whenever the marker's box has any overlap with the
/// textarea's own viewport.
#[gpui::test]
fn composer_paste_keeps_the_chip_on_a_row_clipped_by_the_viewport(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let input_slot = Rc::new(RefCell::new(None));
    let input_slot_for_view = input_slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        // A short auto-grow cap, so the fixture's draft is taller than the
        // frame and its last row is clipped by the bottom edge.
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 2));
        *input_slot_for_view.borrow_mut() = Some(input.clone());
        let probe = cx.new(|_| ComposerPasteScrollProbe { input });
        gpui_component::Root::new(probe, window, cx)
    });
    let input = input_slot
        .borrow()
        .clone()
        .expect("composer input should be created with the root view");
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let marker = inline_composer_attachment_marker(1);
    // Seven filler rows plus the marker row: the textarea's frame shows part
    // of the eighth row, so the marker sits on the clipped bottom edge.
    let mut rows = (0..7)
        .map(|row| format!("filler row {row}"))
        .collect::<Vec<_>>();
    rows.push(marker.clone());
    let text = rows.join("\n");
    let start = text.find(&marker).expect("marker should be present");
    let range = start..start + marker.len();
    cx.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value(text.clone(), window, cx));
    });

    for _ in 0..3 {
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            let _ = window.draw(cx);
        });
    }

    input.read_with(cx, |input, _| {
        let viewport = input.input_bounds();
        let bounds = input
            .range_to_bounds(&range)
            .expect("a marker in the painted text should be laid out");

        // The fixture has to reproduce the reported shape, or it would keep
        // passing without the fix: the last row hangs over the bottom edge.
        assert!(
            bounds.bottom() > viewport.bottom(),
            "the marker row should be clipped by the viewport: \
             marker {bounds:?} viewport {viewport:?}"
        );
        // The row is on screen, so its chip has to be painted too. The old
        // strict-containment test rejected exactly this case, leaving the
        // raw marker glyphs exposed.
        assert!(
            composer_attachment_bounds_are_visible(bounds, viewport),
            "a partly visible marker row must keep its chip: \
             marker {bounds:?} viewport {viewport:?}"
        );
    });
}

#[test]
fn composer_queue_send_mode_defaults_to_auto_and_manual_keeps_force_send_available() {
    let session = VibexSessionId::parse("session_queue_mode").unwrap();
    let mut manual_session_ids = BTreeSet::new();

    assert!(composer_queue_auto_send_enabled(
        &manual_session_ids,
        &session
    ));
    assert!(composer_queue_dispatch_enabled(
        &manual_session_ids,
        &session,
        ComposerQueueDispatchBehavior::Automatic,
    ));

    manual_session_ids.insert(session.as_str().to_string());
    assert!(!composer_queue_auto_send_enabled(
        &manual_session_ids,
        &session
    ));
    assert!(!composer_queue_dispatch_enabled(
        &manual_session_ids,
        &session,
        ComposerQueueDispatchBehavior::Automatic,
    ));
    // An explicit composer send still honors Manual send mode.
    assert!(!composer_queue_dispatch_enabled(
        &manual_session_ids,
        &session,
        ComposerQueueDispatchBehavior::ExplicitSend,
    ));
    assert!(composer_queue_dispatch_enabled(
        &manual_session_ids,
        &session,
        ComposerQueueDispatchBehavior::ForceNext,
    ));
    assert!(composer_queue_dispatch_enabled(
        &manual_session_ids,
        &session,
        ComposerQueueDispatchBehavior::AfterInterrupt,
    ));
    assert!(!composer_queue_dispatch_enabled(
        &manual_session_ids,
        &session,
        ComposerQueueDispatchBehavior::AfterCompletion,
    ));
}

#[test]
fn composer_queue_dispatch_waits_for_a_running_turn_except_for_an_explicit_steer() {
    // An explicit steer is the one handoff that may deliver into the turn it
    // just interrupted; the local pending flag still fences it.
    assert!(composer_queue_session_blocks_dispatch(
        ComposerQueueDispatchBehavior::AfterInterrupt,
        true,
        Some(AgentSessionState::Running),
    ));
    assert!(!composer_queue_session_blocks_dispatch(
        ComposerQueueDispatchBehavior::AfterInterrupt,
        false,
        Some(AgentSessionState::Running),
    ));
    // A submission handoff waits for the turn to end: a snapshot that still
    // says Running is either the turn itself or a lag the fence keeps the
    // queue honest through, never a reason to hand over the next entry.
    assert!(composer_queue_session_blocks_dispatch(
        ComposerQueueDispatchBehavior::AfterCompletion,
        true,
        Some(AgentSessionState::Running),
    ));
    assert!(composer_queue_session_blocks_dispatch(
        ComposerQueueDispatchBehavior::AfterCompletion,
        false,
        Some(AgentSessionState::Running),
    ));
    assert!(composer_queue_session_blocks_dispatch(
        ComposerQueueDispatchBehavior::AfterCompletion,
        false,
        Some(AgentSessionState::NeedsInput),
    ));
    assert!(composer_queue_session_blocks_dispatch(
        ComposerQueueDispatchBehavior::Automatic,
        false,
        Some(AgentSessionState::Running),
    ));
    assert!(composer_queue_session_blocks_dispatch(
        ComposerQueueDispatchBehavior::ForceNext,
        false,
        Some(AgentSessionState::Running),
    ));
    assert!(!composer_queue_session_blocks_dispatch(
        ComposerQueueDispatchBehavior::Automatic,
        false,
        Some(AgentSessionState::Idle),
    ));
}

/// The queue advances one message at a time: the entries behind the message
/// that was just dispatched wait while its turn still occupies its session.
/// The judgment is the session's own state, so a fence can never be
/// stranded by a probe that has not answered.
#[test]
fn the_pre_send_queue_waits_for_the_turn_it_handed_over() {
    // The submission itself is still in flight.
    assert!(composer_queue_fence_waits(
        true,
        Some(AgentSessionState::Idle)
    ));
    // A turn that is still occupying the Agent holds the queue.
    assert!(composer_queue_fence_waits(
        false,
        Some(AgentSessionState::Running)
    ));
    assert!(composer_queue_fence_waits(
        false,
        Some(AgentSessionState::NeedsInput)
    ));
    // A session whose turn has not settled yet holds it too.
    assert!(composer_queue_fence_waits(
        false,
        Some(AgentSessionState::Initializing)
    ));
    // A settled session releases the queue, whatever its last turn was:
    // waiting on a verdict would strand the whole queue behind a session
    // that cannot answer, and a failed stop is still a turn that is over.
    for state in [
        AgentSessionState::Idle,
        AgentSessionState::Error,
        AgentSessionState::Closed,
        AgentSessionState::Archived,
    ] {
        assert!(!composer_queue_fence_waits(false, Some(state)), "{state:?}");
    }
    // A session the workbench no longer tracks cannot hold the queue.
    assert!(!composer_queue_fence_waits(false, None));
}

/// An explicit send is the one gesture that may overtake the queue. A due
/// schedule is never dispatched with one of these behaviors, so it cannot
/// inherit the bypass from the reader's message behind it.
#[test]
fn only_an_explicit_send_may_overtake_the_queue_fence() {
    for behavior in [
        ComposerQueueDispatchBehavior::ForceNext,
        ComposerQueueDispatchBehavior::AfterInterrupt,
        ComposerQueueDispatchBehavior::ExplicitSend,
    ] {
        assert!(
            composer_queue_behavior_is_explicit(behavior),
            "{behavior:?}"
        );
    }
    for behavior in [
        ComposerQueueDispatchBehavior::Automatic,
        ComposerQueueDispatchBehavior::Scheduled,
        ComposerQueueDispatchBehavior::AfterCompletion,
    ] {
        assert!(
            !composer_queue_behavior_is_explicit(behavior),
            "{behavior:?}"
        );
    }
}

/// The queue is one list across sessions: the dispatcher asks for its head,
/// a head that carries a deadline decides its own `Scheduled` behavior, and
/// only then does the explicit-send bypass get a say.
#[test]
fn the_dispatch_head_is_the_queues_first_entry_and_a_schedule_decides_it() {
    let source = crate::app::app_source();
    let maybe_dispatch = source
        .split_once("    fn maybe_dispatch_next_composer_queue_message(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Whether the pre-send queue is still waiting for the turn")
        })
        .map(|(body, _)| body)
        .expect("queue dispatch should remain inspectable");
    let head = maybe_dispatch
        .find("message_schedule::next_queue_message_index(")
        .expect("the dispatcher should ask the queue for its head");
    let scheduled = maybe_dispatch
        .find("ComposerQueueDispatchBehavior::Scheduled")
        .expect("a scheduled head should decide its own behavior");
    let fence = maybe_dispatch
        .find("composer_queue_behavior_is_explicit(behavior)")
        .expect("the fence bypass should read the explicit behavior");
    assert!(head < scheduled);
    assert!(scheduled < fence);
    assert!(maybe_dispatch.contains("self.composer_queue.remove(index);"));
}

#[test]
fn automatic_composer_queue_waits_for_an_incomplete_turn_continuation() {
    // An unobserved revision never auto-sends: it could be an abnormal stop.
    assert!(composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Automatic,
        Some(AgentSessionState::Idle),
        None,
    ));
    assert!(composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Automatic,
        Some(AgentSessionState::Error),
        None,
    ));
    // A probed abnormal stop keeps the queue paused.
    assert!(composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Automatic,
        Some(AgentSessionState::Idle),
        Some(Some(false)),
    ));
    // A probed normal completion releases it.
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Automatic,
        Some(AgentSessionState::Idle),
        Some(Some(true)),
    ));
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Automatic,
        Some(AgentSessionState::Error),
        Some(Some(true)),
    ));
    // A probe that found no conversational turn has nothing to wait for on
    // an Idle session, while an Error session still requires continuation.
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Automatic,
        Some(AgentSessionState::Idle),
        Some(None),
    ));
    assert!(composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Automatic,
        Some(AgentSessionState::Error),
        Some(None),
    ));
    // A due schedule still waits behind an interrupted/errored or confirmed
    // abnormal turn, while a settled Idle session dispatches as before.
    assert!(composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Scheduled,
        Some(AgentSessionState::Error),
        None,
    ));
    assert!(composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Scheduled,
        Some(AgentSessionState::Error),
        Some(None),
    ));
    assert!(composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Scheduled,
        Some(AgentSessionState::Error),
        Some(Some(false)),
    ));
    assert!(composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Scheduled,
        Some(AgentSessionState::Idle),
        Some(Some(false)),
    ));
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Scheduled,
        Some(AgentSessionState::Idle),
        None,
    ));
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::Scheduled,
        Some(AgentSessionState::Idle),
        Some(Some(true)),
    ));
    // Explicit actions bypass the wait.
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::ForceNext,
        Some(AgentSessionState::Error),
        None,
    ));
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::ForceNext,
        Some(AgentSessionState::Error),
        Some(Some(false)),
    ));
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::AfterInterrupt,
        Some(AgentSessionState::Idle),
        None,
    ));
    // A user send from the composer advances the queue even after an
    // abnormal stop: the message is deferred, not paused.
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::ExplicitSend,
        Some(AgentSessionState::Idle),
        Some(Some(false)),
    ));
    assert!(!composer_queue_waits_for_continuation(
        ComposerQueueDispatchBehavior::ExplicitSend,
        Some(AgentSessionState::Idle),
        None,
    ));
}

#[test]
fn submitted_composer_draft_is_cleared_before_async_dispatch() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_submission_poll("))
        .map(|(body, _)| body)
        .expect("composer submission should remain inspectable");
    // Both the native dispatch and the remote twin must clear the
    // captured draft before their own async dispatch begins.
    let native_clear = submit
        .find("input.set_value(\"\", window, cx)")
        .expect("the submitted draft should be cleared");
    let native_dispatch = submit
        .find("let runner = gpui_tokio::Tokio::spawn")
        .expect("message dispatch should remain asynchronous");
    assert!(native_clear < native_dispatch);

    let remote = source
        .split_once("    fn take_composer_message_remote(")
        .and_then(|(_, tail)| tail.split_once("\n    fn dispatch_composer_message_remote("))
        .map(|(body, _)| body)
        .expect("remote composer take should remain inspectable");
    let remote_clear = remote
        .find("input.set_value(\"\", window, cx)")
        .expect("the remote draft should be cleared");
    assert!(remote_clear > 0);
}

#[test]
fn created_session_consumes_its_draft_before_the_initial_turn_completes() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn spawn_new_session_creation_runner("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    let session_ready = submit
        .rfind("NewSessionCreateSignal::SessionReady(")
        .expect("the authoritative session should be handled before its initial turn");
    let clear = submit
        .find("this.clear_submitted_new_session_draft(window, cx);")
        .expect("the submitted new-session draft should be consumed");
    let turn_completion = submit
        .find("let outcome = runner.await;")
        .expect("initial-turn completion should remain asynchronous");

    assert!(session_ready < clear && clear < turn_completion);
    assert!(!submit[turn_completion..].contains("clear_submitted_new_session_draft"));

    let immediate_clear = submit
        .find("self.clear_new_session_message_draft(window, cx);")
        .expect("submission should clear the captured message draft immediately");
    let dispatch = submit
        .find("let runner = Self::spawn_new_session_creation_runner(")
        .expect("session creation should remain asynchronous");
    assert!(immediate_clear < dispatch);
    assert_eq!(
        submit
            .matches("self.clear_new_session_message_draft(window, cx);")
            .count(),
        1
    );
    assert_eq!(
        submit.matches("this.fail_pending_new_session(").count(),
        2,
        "both session-creation failure paths should restore the draft"
    );
    let initial_message_failure = submit
        .split_once("if let Some(error) = initial_message_error")
        .and_then(|(_, tail)| tail.split_once("this.reconcile_sidebar_state();"))
        .map(|(body, _)| body)
        .expect("initial-message failure handling should remain inspectable");
    assert!(
        initial_message_failure.contains("this.queue_agent_failure_hint("),
        "an initial-turn failure joins the session's one failure hint"
    );
    assert!(
        !initial_message_failure.contains("this.runtime_note_error"),
        "a hint of its own would report the same failure twice"
    );
    assert!(
        !initial_message_failure.contains("this.runtime_note ="),
        "an initial-turn failure is a result, not manager progress"
    );
    assert!(
        !initial_message_failure.contains("discard_optimistic_user_message"),
        "a created session must keep the captured user message visible when initialization fails"
    );
    assert!(!initial_message_failure.contains("composer_input"));
    assert!(!initial_message_failure.contains("draft_raw_text"));
    assert!(!initial_message_failure.contains("draft_attachments"));
    assert!(!initial_message_failure.contains("draft_command_entry"));

    let clear_draft = source
        .split_once("    fn clear_submitted_new_session_draft(")
        .and_then(|(_, tail)| tail.split_once("\n    fn current_checkout_for_project("))
        .map(|(body, _)| body)
        .expect("submitted draft cleanup should remain inspectable");
    assert!(clear_draft.contains("self.clear_new_session_message_draft(window, cx);"));
    assert!(clear_draft.contains("self.new_session_draft_initialized = false;"));
    assert!(clear_draft.contains("self.new_session_workspace.reset_after_success();"));
    assert!(clear_draft.contains("self.new_session_attachments.clear();"));
    assert!(clear_draft.contains("self.new_session_command_entry = None;"));
    assert!(clear_draft.contains("input.set_value(\"\", window, cx)"));
    assert!(clear_draft.contains("self.new_session_attachments = attachments;"));
    assert!(clear_draft.contains("self.new_session_command_entry = command_entry;"));
}

#[test]
fn empty_new_session_draft_creates_nothing() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    let refusal = submit
        .find("if !self.new_session_draft_has_content(cx) {")
        .expect("an empty draft must be refused before a session is created");
    let optimistic_session = submit
        .find("let optimistic_session_id = VibexSessionId::new();")
        .expect("session creation should remain inspectable");
    assert!(
        refusal < optimistic_session,
        "the empty-draft refusal must precede every creation step"
    );
    assert_eq!(
        submit
            .matches("if !self.new_session_draft_has_content(cx) {")
            .count(),
        1
    );
    assert!(submit.contains("let (text, attachments) = self.new_session_draft_payload(cx);"));

    let draft_gate = source
        .split_once("    fn new_session_draft_has_content(")
        .and_then(|(_, tail)| tail.split_once("\n    fn select_new_session_target("))
        .map(|(body, _)| body)
        .expect("the new-session draft gate should remain inspectable");
    assert!(
        draft_gate.contains("!text.trim().is_empty() || !attachments.is_empty()"),
        "the gate must read the same payload the submission builds"
    );

    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session panel should remain inspectable");
    assert!(
        panel.contains("&& self.new_session_draft_has_content(cx)"),
        "the create button must stay disabled while the draft is empty"
    );
}

/// The home Composer wears the same top-right pair as a session Composer:
/// the fullscreen control on top and the clock beneath it, in one centred
/// column so the pair lines up with the input's corner.
#[test]
fn new_session_fullscreen_sits_above_the_schedule_control() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session panel should remain inspectable");
    let fullscreen = panel
        .find("Button::new(\"new-session-toggle-expanded\")")
        .expect("the home Composer should offer the fullscreen input");
    let schedule = panel
        .find("self.render_message_schedule_button(")
        .expect("the home Composer should keep its schedule control");
    assert!(
        fullscreen < schedule,
        "the fullscreen control belongs above the clock"
    );
    let normalized = panel.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(
        normalized.contains(
            "v_flex() .flex_none() .items_center() .gap_1() .child( Button::new(\"new-session-toggle-expanded\")"
        ),
        "the pair is one centred column at the input's top-right"
    );
    // The control only expands anything if the page's height chain hands
    // the surface and the textarea the space it is given.
    assert!(normalized.contains("this.new_session_expanded = !this.new_session_expanded;"));
    assert!(panel.contains("this.flex_1().min_h_0()"));
    assert!(panel.contains("this.self_stretch()"));
    let open = source
        .split_once("    fn open_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn clear_submitted_new_session_draft("))
        .map(|(body, _)| body)
        .expect("new-session navigation should remain inspectable");
    assert!(
        open.contains("self.new_session_expanded = false;"),
        "a page opened again starts from the compact shape"
    );
}

/// The expanded home prompt is an editor, exactly like the expanded session
/// Composer: Enter belongs to the draft and the create button sends.
#[test]
fn expanded_new_session_enter_inserts_a_newline() {
    let source = crate::app::app_source();
    let enter = source
        .split_once("    fn handle_new_session_enter(")
        .and_then(|(_, tail)| tail.split_once("\n    fn submit_new_session("))
        .map(|(body, _)| body)
        .expect("the home enter handler should remain inspectable");
    assert!(enter.contains("if !self.new_session_expanded {"));
    assert!(enter.contains("self.submit_new_session(window, cx);"));
    assert!(enter.contains("input.replace(\"\\n\", window, cx)"));
    assert!(enter.contains("ComposerTarget::NewSession"));

    let subscription = source
        .split_once("                &new_session_input,")
        .and_then(|(_, tail)| tail.split_once("InputEvent::Change =>"))
        .map(|(body, _)| body)
        .expect("the home input subscription should remain inspectable");
    assert!(
        subscription.contains("this.handle_new_session_enter(window, cx)"),
        "the Enter path must ask whether the prompt is expanded"
    );
    assert!(
        !subscription.contains("this.submit_new_session(window, cx)"),
        "sending straight from Enter would skip the expanded check"
    );

    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session panel should remain inspectable");
    assert!(
        panel.contains("this.submit_new_session("),
        "the create button stays the way to send an expanded draft"
    );
}

#[test]
fn new_session_submission_opens_the_conversation_before_background_creation() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    let optimistic_message = submit
        .find("let optimistic_message =")
        .expect("the first user message should be projected optimistically");
    let open = submit
        .find("self.open_pending_new_session(")
        .expect("submission should immediately open the pending conversation");
    let background_creation = submit
        .find("let runner = Self::spawn_new_session_creation_runner(")
        .expect("authoritative creation should remain asynchronous");
    assert!(
        source
            .split_once("    fn spawn_new_session_creation_runner(")
            .is_some_and(|(_, tail)| tail.contains("gpui_tokio::Tokio::spawn(cx, async move")),
        "new-session runner must spawn onto Tokio"
    );

    assert!(optimistic_message < open && open < background_creation);
    // The first message is a durable submission, so its outcome is
    // observed like any other send's: a refused first message has to reach
    // the composer row that can hand its text back.
    let locator = submit
        .find("self.composer_submission_locators")
        .expect("the first message should be observed as a durable submission");
    assert!(optimistic_message < locator);
    assert!(submit.contains("self.start_submission_poll(window, cx);"));
    assert!(submit.contains("defer_runtime_materialization: deferred_creation"));
    assert!(submit.contains(".create_session("));
    assert!(
        !submit.contains("self.runtime.clone()")
            && !submit.contains("create_session_with_id(")
            && !submit.contains("create_session_deferred_with_id("),
        "new-session creation must drive the authority facade in both modes"
    );

    let pending_open = source
        .split_once("    fn open_pending_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn update_pending_new_session_workspace("))
        .map(|(body, _)| body)
        .expect("pending-session navigation should remain inspectable");
    let selection = source
        .split_once("    fn select_session_with_history(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_timeline("))
        .map(|(body, _)| body)
        .expect("pending-session selection should remain inspectable");
    assert!(selection.contains("self.clear_sidebar_move_selection();"));
    // The clear is fenced on a real navigation. The authoritative list is
    // re-read on every sidebar invalidation and answers with the session
    // that is already open, so an unconditional clear tore a multi-selection
    // apart once per refresh.
    let clear = selection
        .find("if navigation_changed {\n            self.clear_sidebar_move_selection();")
        .expect("the multi-selection clear must be fenced on real navigation");
    let navigation = selection
        .find("let navigation_changed = self.selected_session_id.as_ref() != Some(&session_id);")
        .expect("the navigation change should be resolved before it is used");
    assert!(navigation < clear);
    let snapshot = pending_open
        .find("self.upsert_session_snapshot(session);")
        .expect("the pending Session should enter the sidebar source immediately");
    let reconcile = pending_open
        .find("self.reconcile_sidebar_state();")
        .expect("the pending Session should be ordered before its first sidebar render");
    let select = pending_open
        .find("self.select_session_with_history(session_id, false, cx);")
        .expect("the pending Session should be selected immediately");
    assert!(snapshot < reconcile && reconcile < select);
    assert!(pending_open.contains("self.select_session_with_history(session_id, false, cx);"));
    assert!(pending_open.contains("self.install_optimistic_user_message(message);"));
    assert!(pending_open.contains("self.set_session_turn_pending(&session_id, true);"));
    assert!(pending_open.contains("self.agent_loading = false;"));
    assert!(!pending_open.contains("self.agent_action_pending = true;"));
}

/// Submitting a draft already opened its conversation, so the authority's
/// acknowledgment has nothing left to choose. A reader who moved on while
/// the creation ran — most visibly to the New Session home, which leaves the
/// new session selected — is left where they went instead of being pulled
/// back when the first response lands.
#[test]
fn a_new_session_acknowledgment_leaves_a_page_the_reader_moved_to() {
    let session = VibexSessionId::parse("session_creating").unwrap();
    let other = VibexSessionId::parse("session_other").unwrap();

    // Still watching the conversation the submit opened: reconcile it.
    assert!(new_session_acknowledgment_may_navigate(
        true,
        Some(&session),
        &session,
        false,
        "agent",
    ));
    // The New Session home keeps the selection but is not the conversation.
    assert!(!new_session_acknowledgment_may_navigate(
        true,
        Some(&session),
        &session,
        true,
        "agent",
    ));
    // Another tab, another session, and a superseded generation all mean the
    // reader navigated away on purpose.
    assert!(!new_session_acknowledgment_may_navigate(
        true,
        Some(&session),
        &session,
        false,
        "management",
    ));
    assert!(!new_session_acknowledgment_may_navigate(
        true,
        Some(&other),
        &session,
        false,
        "agent",
    ));
    assert!(!new_session_acknowledgment_may_navigate(
        false,
        Some(&session),
        &session,
        false,
        "agent",
    ));
    assert!(!new_session_acknowledgment_may_navigate(
        true, None, &session, false, "agent",
    ));

    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    // The acknowledgment cannot decide navigation by generation and
    // selection alone: the home leaves the new session selected.
    let fence = submit
        .find("let still_watching = new_session_acknowledgment_may_navigate(")
        .expect("the acknowledgment should consult the navigation fence");
    let navigate = submit
        .find("this.select_session_with_history(session_id.clone(), false, cx);")
        .expect("the acknowledgment should still reconcile the open conversation");
    assert!(fence < navigate);
    assert!(submit.contains("this.new_session_open,"));
    assert!(submit.contains("&this.ui_state.workbench.active_tab,"));
}

#[test]
fn new_session_keeps_durable_failure_and_message_visible() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");

    assert!(submit.contains("open_session(recovery_session_id)"));
    assert!(submit.contains("NewSessionCreateSignal::SessionReady("));
    assert!(submit.contains("if created_session_id.is_some()"));
    assert!(submit.contains("runtime initialization failed"));

    let initial_message = submit
        .find("let initial_message = if has_initial_message")
        .expect("initial message preparation should remain deferred");
    let announce = submit
        .find("announce_created_session_before_initial_message(")
        .expect("durable session should be announced before its initial message runs");
    assert!(initial_message < announce);
    assert!(submit[initial_message..announce].contains(".send_message_with_mentions("));
    assert!(submit[initial_message..announce].contains(".runtime_selection(session_id.clone())"));
}

#[test]
fn new_session_initial_turn_completion_advances_the_composer_queue() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    let completion = submit
        .split_once("            let outcome = runner.await;")
        .map(|(_, body)| body)
        .expect("new-session completion should remain inspectable");

    let clear_pending = completion
        .find("this.set_session_turn_pending(session_id, false);")
        .expect("the initial turn should clear its local pending fence");
    let dispatch = completion
        .find("this.maybe_dispatch_next_composer_queue_message(")
        .expect("successful initial turns should advance the Composer queue");

    assert!(clear_pending < dispatch);
    assert!(!completion.contains("this.agent_action_pending = false;"));
    assert!(completion.contains("initial_message_completed"));
    assert!(completion.contains("ComposerQueueDispatchBehavior::AfterCompletion"));
    assert!(completion.contains("composer_queue_interrupted_session_ids"));
    // A completion is never a steering answer: the explicit bypass a
    // send-now armed is spent by the settled queue re-evaluation, not by
    // whatever submission happened to finish next.
    assert!(!completion.contains("ComposerQueueDispatchBehavior::AfterInterrupt"));
    assert!(!completion.contains("composer_queue_steering_dispatches"));
    // A failed or cancelled initial turn only skips this dispatch. Pausing
    // the queue is reserved for an explicit user interrupt.
    assert!(!completion.contains("composer_queue_paused_session_ids"));
}

#[test]
fn composer_queue_pause_is_reserved_for_an_explicit_user_interrupt() {
    let source = crate::app::app_source();
    let dispatch = source
        .split_once("    fn dispatch_composer_message(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn maybe_dispatch_next_composer_queue_message(")
        })
        .map(|(body, _)| body)
        .expect("Composer dispatch should remain inspectable");
    let maybe_dispatch = source
        .split_once("    fn maybe_dispatch_next_composer_queue_message(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    fn flush_composer_queue_dispatches_after_continuation(")
        })
        .map(|(body, _)| body)
        .expect("queue dispatch should remain inspectable");
    let flush = source
        .split_once("    fn flush_composer_queue_dispatches_after_continuation(")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_composer_queue_edit("))
        .map(|(body, _)| body)
        .expect("queue re-evaluation should remain inspectable");
    let interrupt = source
        .split_once("    fn interrupt_session_with_queue_behavior(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Sends a queued message"))
        .map(|(body, _)| body)
        .expect("session interrupt should remain inspectable");

    // Waiting for an unobserved or abnormal turn boundary only defers the
    // message; it must never install the paused state. The only pause the
    // dispatch path still installs is the local-runtime error fallback, and
    // it belongs to the hand-over that follows the wait.
    let wait_branch = dispatch
        .split_once("|| waits_for_continuation\n        {")
        .map(|(_, tail)| tail)
        .and_then(|tail| tail.split_once("self.dispatch_admitted_composer_message"))
        .map(|(body, _)| body)
        .expect("the queue wait branch should remain inspectable");
    assert!(wait_branch.contains("probe_composer_queue_turn_status"));
    assert!(!wait_branch.contains("composer_queue_paused_session_ids"));
    assert!(maybe_dispatch.contains("probe_composer_queue_turn_status"));
    assert!(!maybe_dispatch.contains(".insert(session_id.as_str().to_string())"));

    // Only an explicit user interrupt pauses, and the re-evaluation path
    // must leave that pause in place until the user resumes: it retries
    // through the head evaluation, which is where the pause is honored.
    assert!(interrupt.contains("ComposerQueueInterruptBehavior::Pause if has_queued_messages"));
    assert!(interrupt.contains("composer_queue_paused_session_ids"));
    let paused_guard = maybe_dispatch
        .find("composer_queue_paused_session_ids")
        .expect("the head evaluation must honor a user pause");
    let dispatch_call = maybe_dispatch
        .find("let message = self.composer_queue.remove(index);")
        .expect("the head is what the queue hands over");
    assert!(paused_guard < dispatch_call);
    assert!(!flush.contains("composer_queue_paused_session_ids.remove"));
    assert!(flush.contains("self.maybe_dispatch_next_composer_queue_message("));
}

#[test]
fn a_steer_interrupt_leaves_no_explicit_bypass_for_later_completions() {
    let source = crate::app::app_source();
    let completion = source
        .split_once("    fn dispatch_admitted_composer_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn probe_composer_queue_turn_status("))
        .map(|(body, _)| body)
        .expect("submission completion should remain inspectable");
    let flush = source
        .split_once("    fn flush_composer_queue_dispatches_after_continuation(")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_composer_queue_edit("))
        .map(|(body, _)| body)
        .expect("queue re-evaluation should remain inspectable");
    let interrupt = source
        .split_once("    fn interrupt_session_with_queue_behavior(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Sends a queued message"))
        .map(|(body, _)| body)
        .expect("session interrupt should remain inspectable");

    // A submission completion advances the queue with the behavior the
    // submission itself implies. The steering intent is not its answer:
    // spending it there handed whatever finished next the explicit bypass
    // the send-now gesture armed, and one click walked the whole queue out
    // while a turn still held its session.
    assert!(!completion.contains("composer_queue_steering_dispatches"));
    assert!(!completion.contains("composer_queue_steering_session_ids"));

    // The intent is spent once, by the settled queue re-evaluation, and
    // only after the interrupted session has actually settled — and it is
    // spent on the message the reader sent, not on whatever rose to the
    // head by then.
    assert!(flush.contains("composer_queue_steering_dispatches"));
    assert!(flush.contains("composer_queue_handover_must_wait"));
    assert!(flush.contains("dispatch_explicit_queue_message"));
    assert!(flush.contains("ComposerQueueDispatchBehavior::AfterInterrupt"));

    // The interrupt's own hand-over waits for the same evidence: its fresh
    // snapshot must not show a turn still occupying the session.
    assert!(interrupt.contains("composer_queue_handover_must_wait"));
    assert!(interrupt.contains("mark_composer_queue_for_recheck"));
}

#[test]
fn a_send_now_dispatches_only_the_message_the_reader_sent() {
    let source = crate::app::app_source();
    let steer = source
        .split_once("    fn steer_composer_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_composer_queue_send_mode("))
        .map(|(body, _)| body)
        .expect("send-now gesture should remain inspectable");
    let explicit = source
        .split_once("    fn dispatch_explicit_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Whether the pre-send queue is still"))
        .map(|(body, _)| body)
        .expect("explicit dispatch should remain inspectable");

    // The gesture no longer promotes the clicked message to the head: a
    // send of one middle row released every entry in front of it — the
    // queue lost its order, and the jumped-over messages went out with the
    // click instead of waiting their turn.
    assert!(!steer.contains("move_composer_queue_message_to_front"));
    assert!(!steer.contains("promote_composer_queue_message"));
    // The anchor carries a newline so these asserts cannot match their own
    // text in this source.
    assert!(!source.contains("fn promote_composer_queue_message(\n"));
    assert!(!source.contains("fn move_composer_queue_message_to_front(\n"));

    // The clicked message is lifted out at its own position; everything
    // around it stays exactly where it was.
    assert!(explicit.contains(".position(|queued| queued.id == message_id)"));
    assert!(steer.contains("dispatch_explicit_queue_message"));
}

#[test]
fn completed_background_submission_never_navigates_to_a_session() {
    let source = crate::app::app_source();
    let reconciliation = source
        .split_once("    fn apply_submission_states(")
        .and_then(|(_, tail)| tail.split_once("\n    fn dismiss_submission_status("))
        .map(|(body, _)| body)
        .expect("submission reconciliation should remain inspectable");

    assert!(reconciliation.contains("completed_session_ids"));
    assert!(reconciliation.contains("completed_session_ids.contains(session_id.as_str())"));
    assert!(reconciliation.contains("self.timeline.mark_lagged();"));
    assert!(
        reconciliation
            .contains("self.ui_state.workbench.active_tab == \"agent\" && !self.new_session_open")
    );
    assert!(reconciliation.contains("self.refresh_selected_agent_timeline(cx);"));
    assert!(!reconciliation.contains("select_session"));
}

#[test]
fn background_agent_turns_do_not_hold_the_short_action_lock() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_submission_poll("))
        .map(|(body, _)| body)
        .expect("composer submission should remain inspectable");
    assert!(submit.contains("if self.agent_action_pending && !session_running"));
    let normalized_submit = submit.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(normalized_submit.contains(
        "if message.scheduled_at_ms.is_some() || session_running || queue_paused || queue_has_messages"
    ));
    assert!(submit.contains("self.composer_queue.push(message);"));
    assert!(submit.contains("self.set_session_turn_pending(&session_id, true);"));
    assert!(submit.contains("ComposerQueueDispatchBehavior::AfterCompletion"));
    let dispatch = submit
        .split_once("    fn dispatch_composer_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn probe_composer_queue_turn_status("))
        .map(|(body, _)| body)
        .expect("message dispatch completion should remain inspectable");
    let clear = dispatch
        .find("this.set_session_turn_pending(&submitted_session_id, false);")
        .expect("submission should clear its per-session pending state");
    let completion_fence = dispatch
        .find("let active = agent_turn_completion_is_active(")
        .expect("submission completion should remain session-fenced");
    assert!(clear < completion_fence);
    assert!(!submit.contains("self.agent_action_pending = true;"));
    assert!(submit.contains(".detach();"));

    let open_new_session = source
        .split_once("    fn open_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn clear_submitted_new_session_draft("))
        .map(|(body, _)| body)
        .expect("new-session navigation should remain inspectable");
    assert!(!open_new_session.contains("if self.agent_action_pending"));
    assert!(!open_new_session.contains("agent_turn_pending"));

    let new_session_submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    assert!(new_session_submit.contains("self.pending_new_session.is_some()"));

    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_project("))
        .map(|(body, _)| body)
        .expect("sidebar should remain inspectable");
    let new_session_button = sidebar
        .split_once("Button::new(\"sidebar-new-session\")")
        .and_then(|(_, tail)| tail.split_once("Button::new(\"sidebar-config-center\")"))
        .map(|(body, _)| body)
        .expect("sidebar New Session button should remain inspectable");
    assert!(!new_session_button.contains(".disabled(self.agent_action_pending)"));

    let runtime_switch = source
        .split_once("    fn request_runtime_selection(")
        .and_then(|(_, tail)| tail.split_once("\n    fn cancel_runtime_switch("))
        .map(|(body, _)| body)
        .expect("runtime selection should remain inspectable");
    assert!(!runtime_switch.contains("if self.agent_action_pending"));
    assert!(!runtime_switch.contains("agent_turn_pending"));
    assert!(runtime_switch.contains("self.optimistic_runtime_selections"));
    assert!(runtime_switch.contains("request_pending_runtime_selection"));

    // A new session's draft selection is display state until creation
    // acknowledges it; reconciling it during creation would write a desired
    // runtime into a session whose first switch has not committed yet.
    let reconcile = source
        .split_once("    fn reconcile_optimistic_runtime_selection(")
        .and_then(|(_, tail)| tail.split_once("\n    fn request_pending_runtime_selection("))
        .map(|(body, _)| body)
        .expect("optimistic runtime reconciliation should remain inspectable");
    let pending_guard = reconcile
        .find("self\n            .pending_new_session")
        .or_else(|| reconcile.find("pending_new_session"))
        .expect("creation must gate the optimistic reconciliation");
    let optimistic_lookup = reconcile
        .find("self\n            .optimistic_runtime_selections")
        .or_else(|| reconcile.find("optimistic_runtime_selections"))
        .expect("the reconciliation must read the optimistic selection");
    assert!(
        pending_guard < optimistic_lookup,
        "the pending-creation guard must run before the optimistic selection is reconciled"
    );
    let request = source
        .split_once("    fn request_pending_runtime_selection(")
        .and_then(|(_, tail)| tail.split_once("\n    fn selected_agent_session_state("))
        .map(|(body, _)| body)
        .expect("runtime selection writes should remain inspectable");
    let normalized = request
        .find("if persisted != requested_desired")
        .expect("a normalized answer must replace the optimistic selection");
    let apply = request
        .find("this.apply_runtime_selection_state(")
        .expect("the accepted state must be applied");
    assert!(
        normalized < apply,
        "the normalized selection must be adopted before the state is reconciled again"
    );
}

#[test]
fn runtime_cancellation_blocks_only_its_own_session_controls() {
    let first = VibexSessionId::parse("session_first").unwrap();
    let second = VibexSessionId::parse("session_second").unwrap();
    let pending = BTreeSet::from([first.as_str().to_string()]);

    assert!(runtime_selection_cancellation_is_pending(
        Some(&first),
        &pending
    ));
    assert!(!runtime_selection_cancellation_is_pending(
        Some(&second),
        &pending
    ));
    assert!(!runtime_selection_cancellation_is_pending(None, &pending));

    let source = crate::app::app_source();
    let cancel = source
        .split_once("    fn cancel_runtime_switch(")
        .and_then(|(_, tail)| tail.split_once("\n    fn begin_sidebar_rename("))
        .map(|(body, _)| body)
        .expect("runtime cancellation should remain inspectable");
    assert!(!cancel.contains("self.agent_action_pending"));
    assert!(!cancel.contains("this.agent_action_pending"));
    let release = cancel
        .find("this.runtime_selection_cancellations_in_flight")
        .expect("the per-session cancellation lock should be released");
    let active_fence = cancel
        .find("let active = this.session_generation == generation")
        .expect("results should remain fenced to the active session");
    assert!(release < active_fence);
}

#[test]
fn new_session_draft_is_not_cleared_by_existing_session_navigation() {
    let source = crate::app::app_source();
    let open_new_session = source
        .split_once("    fn open_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn clear_submitted_new_session_draft("))
        .map(|(body, _)| body)
        .expect("new-session navigation should remain inspectable");
    let initialize = open_new_session
        .find("if initialize_draft")
        .expect("draft reset should be explicitly fenced");
    let clear_attachments = open_new_session
        .find("self.new_session_attachments.clear()")
        .expect("a fresh draft should clear stale attachments");
    let clear_text = open_new_session
        .find("input.set_value(\"\", window, cx)")
        .expect("a fresh draft should clear stale text");
    assert!(initialize < clear_attachments);
    assert!(initialize < clear_text);

    let select_session = source
        .split_once("    fn select_session_with_history(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_session_timeline("))
        .map(|(body, _)| body)
        .expect("session selection should remain inspectable");
    assert!(!select_session.contains("new_session_attachments.clear"));
    assert!(!select_session.contains("new_session_input"));
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    pub(crate) fn refresh_workspace_contexts("))
        .map(|(body, _)| body)
        .expect("agent overview should remain inspectable");
    assert!(!overview.contains("this.new_session_draft_initialized = sessions_empty;"));
}

#[test]
fn empty_session_startup_runs_the_normal_new_session_initialization_flow() {
    let source = crate::app::app_source();
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    pub(crate) fn refresh_workspace_contexts("))
        .map(|(body, _)| body)
        .expect("agent overview should remain inspectable");
    assert!(overview.contains("this.new_session_open && !this.new_session_draft_initialized"));
    assert!(overview.contains("this.initial_new_session_setup_pending ="));

    let render = source
        .split_once("impl Render for VibexWorkbench")
        .map(|(_, body)| body)
        .expect("workbench render should remain inspectable");
    let pending = render
        .find("if self.initial_new_session_setup_pending")
        .expect("empty-session startup should defer window-aware setup");
    let open = render
        .find("this.open_new_session(None, window, cx);")
        .expect("startup should reuse the normal New Session flow");
    assert!(pending < open);
}

/// Losing the open session is not a prompt to choose one: the workbench
/// already knows what the reader wants next, because removing the session
/// is what closed it. The render pass runs the window-aware half of the
/// navigation the removal asked for, and it only runs it while the home is
/// still open and nothing has been selected in the meantime.
#[test]
fn removing_the_open_session_defers_the_new_session_home_setup_to_render() {
    let source = crate::app::app_source();
    let render = source
        .split_once("impl Render for VibexWorkbench")
        .map(|(_, body)| body)
        .expect("workbench render should remain inspectable");
    let pending = render
        .find("if self.session_removal_new_session_pending {")
        .expect("a removal should defer its window-aware setup");
    let open = render[pending..]
        .find("this.open_new_session(None, window, cx);")
        .expect("a removal should reuse the normal New Session flow");
    let guard = render[pending..pending + open]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(guard.contains(
        "if this.new_session_open && this.selected_session_id.is_none() && !this.bot_shell.bot_mode"
    ));

    // The flag is consumed by the frame that acts on it, so a later render
    // cannot repeat the navigation.
    assert!(render[pending..].contains("self.session_removal_new_session_pending = false;"));
}

/// The tab that was drawing the removed session is the only one that
/// navigates: an archive the background pass runs while the reader is in
/// settings must not pull them out of the page they are reading.
#[test]
fn only_the_agent_tab_opens_the_new_session_home_after_a_removal() {
    assert!(session_removal_opens_new_session_home("agent"));
    assert!(!session_removal_opens_new_session_home("management"));
    assert!(!session_removal_opens_new_session_home("usage"));
}

#[test]
fn overview_refresh_preserves_an_explicit_new_session_navigation() {
    assert!(resolve_initial_new_session_open(
        true,
        false,
        StartupDestination::RestoreWorkbench,
    ));
    assert!(resolve_initial_new_session_open(
        false,
        true,
        StartupDestination::RestoreWorkbench,
    ));
    assert!(resolve_initial_new_session_open(
        false,
        false,
        StartupDestination::NewSession,
    ));
    assert!(!resolve_initial_new_session_open(
        false,
        false,
        StartupDestination::RestoreWorkbench,
    ));

    let source = crate::app::app_source();
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    pub(crate) fn refresh_workspace_contexts("))
        .map(|(body, _)| body)
        .expect("agent overview should remain inspectable");
    let initial_state = overview
        .find("this.new_session_open = resolve_initial_new_session_open(")
        .expect("initial new-session state should preserve explicit navigation");
    let guarded_selection = overview
        .find("if this.new_session_open {")
        .expect("overview selection should be fenced by the new-session home");
    let session_selection = overview
        .find("this.select_session_with_history(session_id, false, cx);")
        .expect("overview should still select a session when the home is closed");
    assert!(initial_state < guarded_selection);
    assert!(guarded_selection < session_selection);
    assert!(overview.contains("this.finish_startup_loading(cx);"));
}

/// Lifting a queued message into an empty Composer and sending it rewrites
/// the same queue entry in place: the message keeps its slot, keeps the
/// queue from advancing past it while it is being edited, and keeps the
/// deadline it already carried.
#[gpui::test]
fn composer_queue_message_edits_in_the_composer_keep_its_queue_slot(cx: &mut TestAppContext) {
    struct QueueEditWorkbenchProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for QueueEditWorkbenchProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        QueueEditWorkbenchProbe { workbench }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());
    let selection = SessionRuntimeSelection::provider(
        AgentId::parse("agent-edit").unwrap(),
        ProviderProfileId::parse("provider_edit").unwrap(),
        "model-edit",
    );
    let session_id = VibexSessionId::parse("session_queue_edit").unwrap();

    workbench.update_in(cx, |workbench: &mut VibexWorkbench, window, cx| {
        workbench.composer_queue = vec![ComposerQueueMessage {
            id: 7,
            session_id: session_id.clone(),
            desired_runtime: selection.clone(),
            text: "queued draft".into(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: None,
            mentions: Vec::new(),
            dispatch_key: mint_composer_queue_dispatch_key(),
        }];
        workbench.view_session_id = Some(session_id.clone());
        workbench
            .composer_queue_manual_session_ids
            .insert(session_id.as_str().to_string());

        let head_blocked_before = workbench.queue_message_is_being_edited(7);
        workbench.begin_composer_queue_edit(7, window, cx);
        assert!(
            !head_blocked_before,
            "the queue only blocks once an editor is open"
        );
        assert!(
            workbench.composer_queue_edit_in_composer.is_some(),
            "an empty composer lifts the message into the input"
        );
        assert_eq!(workbench.composer_queue_editing_id, None);
        assert!(
            workbench.queue_message_is_being_edited(7),
            "the lifted message must hold its session's queue head"
        );
        let input = workbench.composer_input.clone().expect("composer input");
        let text = input.read(cx).value().to_string();
        assert!(
            text.contains("queued draft"),
            "the queued text should be editable in the composer: {text}"
        );

        input.update(cx, |input, cx| input.set_value("edited body", window, cx));
        assert!(
            workbench.submit_edited_composer_queue_message(
                workbench.composer_queue_edit_in_composer.unwrap(),
                window,
                cx,
            ),
            "the send should be handled by the in-place rewrite"
        );
        assert_eq!(workbench.composer_queue_edit_in_composer, None);
        assert_eq!(workbench.composer_queue.len(), 1);
        let edited = &workbench.composer_queue[0];
        assert_eq!(edited.id, 7, "the entry keeps its own queue slot");
        assert_eq!(edited.text, "edited body");
        assert_eq!(edited.scheduled_at_ms, None);
        assert!(
            workbench.composer_drafts.get(session_id.as_str()).is_none(),
            "the lifted draft must not resurrect or reschedule itself"
        );
    });
}

/// Editing a scheduled queued message keeps its deadline: the entry keeps
/// waiting for the same time, and only a schedule the reader picked in the
/// Composer replaces it.
#[gpui::test]
fn composer_queue_edit_keeps_the_message_deadline(cx: &mut TestAppContext) {
    struct QueueEditScheduleProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for QueueEditScheduleProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    cx.update(gpui_component::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        QueueEditScheduleProbe { workbench }
    });
    let workbench = probe.read_with(cx, |probe, _| probe.workbench.clone());
    let selection = SessionRuntimeSelection::provider(
        AgentId::parse("agent-schedule-edit").unwrap(),
        ProviderProfileId::parse("provider_schedule_edit").unwrap(),
        "model-schedule-edit",
    );
    let session_id = VibexSessionId::parse("session_queue_schedule_edit").unwrap();
    let original_deadline = unix_timestamp_ms() + 3_600_000;

    workbench.update_in(cx, |workbench: &mut VibexWorkbench, window, cx| {
        workbench.composer_queue = vec![ComposerQueueMessage {
            id: 9,
            session_id: session_id.clone(),
            desired_runtime: selection.clone(),
            text: "scheduled draft".into(),
            attachments: Vec::new(),
            command_invocation: None,
            scheduled_at_ms: Some(original_deadline),
            mentions: Vec::new(),
            dispatch_key: mint_composer_queue_dispatch_key(),
        }];
        workbench.view_session_id = Some(session_id.clone());

        workbench.begin_composer_queue_edit(9, window, cx);
        let input = workbench.composer_input.clone().expect("composer input");
        input.update(cx, |input, cx| {
            input.set_value("edited scheduled body", window, cx)
        });
        assert!(
            workbench.submit_edited_composer_queue_message(
                workbench.composer_queue_edit_in_composer.unwrap(),
                window,
                cx,
            ),
            "the send should be handled by the in-place rewrite"
        );
        assert_eq!(
            workbench.composer_queue[0].scheduled_at_ms,
            Some(original_deadline),
            "an edit keeps the scheduled deadline the entry already carried"
        );
        assert_eq!(workbench.composer_queue[0].text, "edited scheduled body");

        // A deadline picked while the message sits in the composer wins.
        workbench.begin_composer_queue_edit(9, window, cx);
        input.update(cx, |input, cx| {
            input.set_value("rescheduled body", window, cx)
        });
        let content = workbench
            .composer_input
            .clone()
            .expect("composer input")
            .read(cx)
            .content();
        workbench.composer_drafts.save(
            session_id.as_str(),
            ComposerDraft {
                content,
                attachments: Vec::new(),
                command_entry: None,
                attachment_serial: 0,
                schedule: Some(MessageSchedule::After(600)),
            },
        );
        let before = unix_timestamp_ms();
        assert!(workbench.submit_edited_composer_queue_message(
            workbench.composer_queue_edit_in_composer.unwrap(),
            window,
            cx,
        ));
        let rescheduled = workbench.composer_queue[0]
            .scheduled_at_ms
            .expect("the picked schedule should replace the deadline");
        assert!(
            rescheduled >= before + 600_000 && rescheduled <= unix_timestamp_ms() + 600_000,
            "the composer's countdown should become the new deadline: {rescheduled}"
        );
        assert_eq!(workbench.composer_queue[0].text, "rescheduled body");
    });
}

#[test]
fn composer_queue_reorders_only_within_a_session() {
    let selection = SessionRuntimeSelection::provider(
        AgentId::parse("agent-queue").unwrap(),
        ProviderProfileId::parse("provider_queue").unwrap(),
        "model-queue",
    );
    let queued = |id, session: &str| ComposerQueueMessage {
        id,
        session_id: VibexSessionId::parse(session).unwrap(),
        desired_runtime: selection.clone(),
        text: format!("message {id}"),
        attachments: Vec::new(),
        command_invocation: None,
        scheduled_at_ms: None,
        mentions: Vec::new(),
        dispatch_key: mint_composer_queue_dispatch_key(),
    };
    let mut queue = vec![
        queued(1, "session_queue_a"),
        queued(4, "session_queue_b"),
        queued(2, "session_queue_a"),
        queued(3, "session_queue_a"),
    ];

    assert!(reorder_composer_queue_message(&mut queue, 3, 1, false));
    assert_eq!(
        queue
            .iter()
            .filter(|message| message.session_id.as_str() == "session_queue_a")
            .map(|message| message.id)
            .collect::<Vec<_>>(),
        [3, 1, 2]
    );
    assert!(!reorder_composer_queue_message(&mut queue, 1, 4, true));
    // Reordering keeps the messages of other sessions where they are; it
    // never promotes one entry past them. A send-now is not a reorder: it
    // lifts one message out of the queue and leaves this order standing.
    assert_eq!(
        queue
            .iter()
            .filter(|message| message.session_id.as_str() == "session_queue_a")
            .map(|message| message.id)
            .collect::<Vec<_>>(),
        [3, 1, 2]
    );
}

#[test]
fn composer_queue_ui_exposes_icon_send_edit_delete_actions_without_a_more_menu() {
    let source = crate::app::app_source();
    let queue = source
        .split_once("    fn render_composer_queue(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer("))
        .map(|(body, _)| body)
        .expect("composer queue renderer should remain inspectable");

    assert!(queue.contains("Queue paused because you interrupted"));
    assert!(queue.contains("resume-composer-queue"));
    assert!(queue.contains("IconName::Play"));
    assert!(!queue.contains("message_count"));
    assert!(!queue.contains(".label(locale::text(\"Resume\""));
    assert!(queue.contains("send-composer-queue"));
    assert!(queue.contains("native-steer-composer-queue"));
    assert!(queue.contains("native_steering_available"));
    assert!(queue.contains("native_steer_composer_queue_message"));
    assert!(queue.contains("edit-composer-queue"));
    assert!(queue.contains("delete-composer-queue"));
    assert!(queue.contains("begin_composer_queue_edit"));
    assert!(queue.contains("icons/vibex/send.svg"));
    assert!(queue.contains("icons/vibex/pencil.svg"));
    assert!(queue.contains("icons/vibex/trash-2.svg"));
    assert!(queue.contains("icons/vibex/corner-down-right.svg"));
    assert!(queue.contains("toggle-composer-queue-send-mode"));
    assert!(queue.contains("Auto send"));
    assert!(queue.contains("Manual send"));
    assert!(queue.contains("clear-composer-queue"));
    assert!(queue.contains("clear_composer_queue"));
    assert!(!queue.contains("composer-queue-menu"));
    assert!(!queue.contains("Turn off queueing"));
    assert!(!queue.contains("More actions"));
    assert!(queue.contains("ComposerQueueDrag"));
    assert!(queue.contains("render_composer_queue_inline_content"));
    assert!(source.contains("user_message_inline_segments"));
    assert!(source.contains("composer-queue-attachment-"));

    let header = queue
        .find("composer-queue-header")
        .expect("queue header should render first");
    let paused_notice = queue
        .find("Queue paused because you interrupted")
        .expect("paused notice should remain visible");
    let resume = queue
        .find("resume-composer-queue")
        .expect("resume action should remain reachable");
    let rows = queue
        .find("for message in messages")
        .expect("queued message rows should still render");
    assert!(header < paused_notice && paused_notice < rows);
    assert!(header < resume && resume < rows);

    let interrupt = source
        .split_once("    fn interrupt_session_with_queue_behavior(")
        .and_then(|(_, tail)| tail.split_once("\n    fn continue_session("))
        .map(|(body, _)| body)
        .expect("interrupt behavior should remain inspectable");
    assert!(interrupt.contains("ComposerQueueInterruptBehavior::Pause"));
    assert!(interrupt.contains("ComposerQueueInterruptBehavior::Steer"));
    assert!(interrupt.contains("turn_was_locally_pending"));
    // The steering arm no longer lifts the hold the rest of the queue
    // waits under, and its hand-over spends the intent the gesture armed.
    assert!(!interrupt.contains("composer_queue_paused_session_ids\n            .remove"));
    assert!(interrupt.contains("composer_queue_steering_dispatches"));
    assert!(interrupt.contains("dispatch_explicit_queue_message"));
    assert!(interrupt.contains("ComposerQueueDispatchBehavior::AfterInterrupt"));
}

#[test]
fn native_steer_queue_action_falls_back_to_interrupt_and_resend() {
    let source = crate::app::app_source();
    let handler = source
        .split_once("    fn native_steer_composer_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn continue_session("))
        .map(|(body, _)| body)
        .expect("native steer handler should remain inspectable");
    assert!(handler.contains("SteerAgentMessageRequest"));
    assert!(handler.contains("SteerMessageOutcome::Injected"));
    assert!(handler.contains("this.steer_composer_queue_message(message_id, window, cx)"));
    assert!(handler.contains("install_optimistic_user_message"));

    // The affordance is gated on the probed runtime capability, never on a
    // hard-coded agent id.
    assert!(source.contains("native_steering_supported_session_ids"));
    assert!(source.contains("native_steering_probed_generations"));
    assert!(source.contains("fn maybe_probe_native_steering("));
    assert!(source.contains("native_steering_supported("));
}

#[test]
fn mobile_and_background_send_queued_message_now_prefers_native_steer_and_falls_back_without_selection()
 {
    let source = crate::app::app_source();

    // The mobile/remote queue bridge send-now mutation routes through
    // `send_queued_message_now` so active sessions prefer native steering
    // and gracefully fall back to interrupt + resend regardless of which
    // session desktop currently views.
    let mobile_action = source
        .split_once("QueueWorkDeferred::SendNow { message_id } => {")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_sidebar_auto_archive_schedule("))
        .map(|(body, _)| body)
        .expect("queue bridge send-now handler should remain inspectable");
    assert!(mobile_action.contains("this.send_queued_message_now(message_id, window, cx)"));

    // `send_queued_message_now` tries native steering while active (when not
    // known unsupported and without mentions/slash commands), and falls back
    // to `steer_composer_queue_message`.
    let send_now = source
        .split_once("    fn send_queued_message_now(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Sends one queued message now"))
        .map(|(body, _)| body)
        .expect("send_queued_message_now should remain inspectable");
    assert!(send_now.contains("self.native_steer_composer_queue_message(message_id, window, cx)"));
    assert!(send_now.contains("self.steer_composer_queue_message(message_id, window, cx)"));
    assert!(send_now.contains("message.command_invocation.is_none()"));

    // `steer_composer_queue_message` must NOT require `selected_session_id`
    // to match the target session, and must target the message's own session.
    let steer = source
        .split_once("    fn steer_composer_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_composer_queue_send_mode("))
        .map(|(body, _)| body)
        .expect("steer_composer_queue_message should remain inspectable");
    assert!(!steer.contains("self.selected_session_id.as_ref() == Some(&session_id)"));
    assert!(steer.contains("self.interrupt_session_by_id_with_queue_behavior("));

    // Both interrupt handover and native steering must survive session switches
    // (detached per-session tasks gated by `authority_generation`), and native
    // steer fallback must discard its tentative optimistic user message row.
    let interrupt_by_id = source
        .split_once("    fn interrupt_session_by_id_with_queue_behavior(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Sends a queued message into the running turn")
        })
        .map(|(body, _)| body)
        .expect("interrupt_session_by_id_with_queue_behavior should remain inspectable");
    assert!(interrupt_by_id.contains("this.authority_generation != authority_generation"));
    assert!(interrupt_by_id.contains("this.in_flight_interrupt_sessions"));
    assert!(interrupt_by_id.contains(".detach();"));

    let native_steer = source
        .split_once("    fn native_steer_composer_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn continue_session("))
        .map(|(body, _)| body)
        .expect("native_steer_composer_queue_message should remain inspectable");
    assert!(native_steer.contains("this.authority_generation != authority_generation"));
    assert!(native_steer.contains("this.in_flight_native_steer_message_ids"));
    assert!(native_steer.contains("discard_optimistic_user_message_by_item_id"));
    assert!(native_steer.contains(".detach();"));
    assert!(native_steer.contains("queued.scheduled_at_ms = None;"));
}

#[gpui::test]
fn in_flight_native_steer_and_interrupt_guard_queue_dispatch_and_capability_routing(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        gpui_tokio::init(cx);
        cx.set_reduce_motion(true);
    });
    let offline = Arc::new(vibex_backend::DisconnectedBackend);
    let facade = BackendFacade::new(
        vibex_backend::BackendCapabilitySnapshot::disconnected_v1(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline,
    );
    let workbench = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = VibexWorkbench::with_initial_state(
                None,
                DesktopUiStateV1::default(),
                None,
                window,
                cx,
            );
            view.backend = Some(facade);
            view
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let project_id = ProjectId::parse("project_steer_guard").unwrap();
    let workspace_id = vibex_core::WorkspaceId::parse("workspace_steer_guard").unwrap();
    let session_a = VibexSessionId::parse("session_steer_a").unwrap();
    let session_b = VibexSessionId::parse("session_steer_b").unwrap();
    let runtime = SessionRuntimeSelection::provider(
        AgentId::parse("codex").unwrap(),
        ProviderProfileId::parse("provider_test").unwrap(),
        "gpt-5",
    );
    let future_ms = unix_timestamp_ms() + 60_000;
    let make_session = |id: &VibexSessionId, state: AgentSessionState| AgentSession {
        id: id.clone(),
        title: id.as_str().to_string(),
        project_id: project_id.clone(),
        workspace_id: workspace_id.clone(),
        workspace_root: "/workspace/steer_guard".into(),
        workspace_mode: WorkspaceMode::CurrentCheckout,
        agent_id: AgentId::parse("codex").unwrap(),
        state,
        safety: AgentSessionSafety::workspace_write_ask_on_risk(),
        created_at_ms: 100,
        updated_at_ms: 200,
        last_message_at_ms: 250,
        archived_at_ms: None,
        deleted_at_ms: None,
        tools: Default::default(),
        transport: vibex_core::SessionTransport::Acp,
        terminal: None,
    };

    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            this.sessions = vec![
                make_session(&session_a, AgentSessionState::Idle),
                make_session(&session_b, AgentSessionState::Idle),
            ];
            this.selected_session_id = Some(session_b.clone());
            this.cache_auto_continue_turn_status(&session_a, 200, Some(true), cx);
            this.cache_auto_continue_turn_status(&session_b, 200, Some(true), cx);
            this.composer_queue = vec![
                ComposerQueueMessage {
                    id: 1,
                    session_id: session_a.clone(),
                    desired_runtime: runtime.clone(),
                    text: "first".into(),
                    attachments: Vec::new(),
                    command_invocation: None,
                    scheduled_at_ms: None,
                    mentions: Vec::new(),
                    dispatch_key: mint_composer_queue_dispatch_key(),
                },
                ComposerQueueMessage {
                    id: 2,
                    session_id: session_a.clone(),
                    desired_runtime: runtime.clone(),
                    text: "second".into(),
                    attachments: Vec::new(),
                    command_invocation: None,
                    scheduled_at_ms: Some(future_ms),
                    mentions: Vec::new(),
                    dispatch_key: mint_composer_queue_dispatch_key(),
                },
            ];

            // While msg 1's native steer is in flight on session_a, handover
            // and automatic queue dispatch for session_a must block (while
            // session_b stays unblocked) and steer/send-now on msg 2 must
            // return early without wiping msg 2's schedule.
            this.in_flight_native_steer_message_ids
                .insert(1, session_a.clone());
            assert!(this.composer_queue_handover_must_wait(&session_a));
            assert!(!this.composer_queue_handover_must_wait(&session_b));
            assert!(!this.maybe_dispatch_next_composer_queue_message(
                Some(&session_a),
                ComposerQueueDispatchBehavior::Automatic,
                window,
                cx,
            ));
            assert_eq!(this.composer_queue.len(), 2);

            this.steer_composer_queue_message(2, window, cx);
            assert_eq!(this.composer_queue[1].scheduled_at_ms, Some(future_ms));
            this.native_steer_composer_queue_message(2, window, cx);
            assert!(!this.in_flight_native_steer_message_ids.contains_key(&2));
            assert_eq!(this.composer_queue[1].scheduled_at_ms, Some(future_ms));

            // Same guards while an interrupt is in flight on session_a.
            this.in_flight_native_steer_message_ids.clear();
            this.in_flight_interrupt_sessions
                .insert(session_a.as_str().to_string());
            assert!(this.composer_queue_handover_must_wait(&session_a));
            assert!(!this.maybe_dispatch_next_composer_queue_message(
                Some(&session_a),
                ComposerQueueDispatchBehavior::Automatic,
                window,
                cx,
            ));
            this.steer_composer_queue_message(2, window, cx);
            assert_eq!(this.composer_queue[1].scheduled_at_ms, Some(future_ms));

            // An in-flight or cold idle probe (recorded only in
            // `native_steering_probed_generations`) must NOT bypass native
            // steering when `send_queued_message_now` runs on an active
            // session.
            this.in_flight_interrupt_sessions.clear();
            this.sessions[0].state = AgentSessionState::Running;
            this.native_steering_probed_generations
                .insert(session_a.as_str().to_string(), 1);
            this.send_queued_message_now(1, window, cx);
            assert!(
                this.in_flight_native_steer_message_ids.contains_key(&1),
                "probed_generations without explicit unsupported verdict must still attempt native steering"
            );
            assert!(!this.in_flight_interrupt_sessions.contains(session_a.as_str()));

            // Once explicitly marked unsupported, `send_queued_message_now`
            // skips native steering and goes straight to interrupt + resend.
            this.in_flight_native_steer_message_ids.clear();
            this.native_steering_unsupported_session_ids
                .insert(session_a.as_str().to_string());
            this.send_queued_message_now(2, window, cx);
            assert!(!this.in_flight_native_steer_message_ids.contains_key(&2));
            assert!(this.in_flight_interrupt_sessions.contains(session_a.as_str()));
            assert_eq!(
                this.composer_queue_steering_dispatches
                    .get(session_a.as_str()),
                Some(&2)
            );
            assert_eq!(this.composer_queue[1].scheduled_at_ms, None);
        });
    });
}

#[gpui::test]
fn background_initial_turn_interrupt_preserves_selected_session_action_lock(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        gpui_tokio::init(cx);
        cx.set_reduce_motion(true);
    });
    let offline = Arc::new(vibex_backend::DisconnectedBackend);
    let facade = BackendFacade::new(
        vibex_backend::BackendCapabilitySnapshot::disconnected_v1(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline.clone(),
        offline,
    );
    let workbench = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut view = VibexWorkbench::with_initial_state(
                None,
                DesktopUiStateV1::default(),
                None,
                window,
                cx,
            );
            view.backend = Some(facade);
            view
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let selected_id = VibexSessionId::parse("session_selected_busy").unwrap();
    let background_id = VibexSessionId::parse("session_bg_initial").unwrap();
    let selected_pending_id = VibexSessionId::parse("session_selected_initial").unwrap();

    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            // Background initial-turn interrupt while another selected
            // session holds `agent_action_pending` must signal cancellation
            // without claiming or releasing the selected session's lock.
            this.selected_session_id = Some(selected_id.clone());
            this.agent_action_pending = true;
            let (bg_tx, bg_rx) = watch::channel(false);
            this.pending_initial_turn_interrupts
                .insert(background_id.as_str().to_string(), bg_tx);

            this.interrupt_session_by_id_with_queue_behavior(
                background_id.clone(),
                ComposerQueueInterruptBehavior::Steer,
                window,
                cx,
            );
            assert!(*bg_rx.borrow());
            assert!(this.agent_action_pending);
            assert!(
                !this
                    .pending_initial_turn_interrupt_locks
                    .contains(background_id.as_str())
            );
            let held = this
                .pending_initial_turn_interrupt_locks
                .remove(background_id.as_str());
            this.release_initial_turn_interrupt_lock(held);
            assert!(
                this.agent_action_pending,
                "settling a background initial-turn interrupt must not clear another session's action lock"
            );

            // Selected initial-turn interrupt acquires ownership and
            // releases it when settled.
            this.selected_session_id = Some(selected_pending_id.clone());
            this.agent_action_pending = false;
            let (sel_tx, sel_rx) = watch::channel(false);
            this.pending_initial_turn_interrupts
                .insert(selected_pending_id.as_str().to_string(), sel_tx);

            this.interrupt_session_by_id_with_queue_behavior(
                selected_pending_id.clone(),
                ComposerQueueInterruptBehavior::Pause,
                window,
                cx,
            );
            assert!(*sel_rx.borrow());
            assert!(this.agent_action_pending);
            assert!(
                this.pending_initial_turn_interrupt_locks
                    .contains(selected_pending_id.as_str())
            );
            let held = this
                .pending_initial_turn_interrupt_locks
                .remove(selected_pending_id.as_str());
            assert!(held);
            this.release_initial_turn_interrupt_lock(held);
            assert!(!this.agent_action_pending);
        });
    });
}

#[test]
fn paused_composer_queue_holds_new_messages_and_clears_when_drained() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn take_composer_message("))
        .map(|(body, _)| body)
        .expect("Composer submission should remain inspectable");
    let explicit_dispatch = source
        .split_once("    fn dispatch_explicit_queue_message(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Whether the pre-send queue is still waiting")
        })
        .map(|(body, _)| body)
        .expect("explicit queue dispatch should remain inspectable");
    let delete = source
        .split_once("    fn delete_composer_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn clear_empty_composer_queue_pause("))
        .map(|(body, _)| body)
        .expect("queue delete should remain inspectable");
    let native_steer = source
        .split_once("    fn native_steer_composer_queue_message(")
        .and_then(|(_, tail)| tail.split_once("\n    fn continue_session("))
        .map(|(body, _)| body)
        .expect("native steer handler should remain inspectable");

    // A paused queue with held messages keeps new composer sends behind the
    // held entries instead of jumping ahead of them.
    assert!(submit.contains("let queue_paused = queue_has_messages"));
    assert!(submit.contains("|| queue_paused"));

    // Draining the last held message by any path clears the pause state so
    // the next turn's queue does not inherit a ghost pause.
    assert!(explicit_dispatch.contains("self.clear_empty_composer_queue_pause("));
    assert!(delete.contains("self.clear_empty_composer_queue_pause("));
    assert!(native_steer.contains("this.clear_empty_composer_queue_pause("));
}

#[test]
fn queued_message_delivery_distinguishes_resend_from_an_ordinary_prompt() {
    // Only the resend action interrupts the running turn before it
    // delivers, so only it may claim that history on the timeline.
    assert_eq!(
        composer_queue_message_delivery(ComposerQueueDispatchBehavior::AfterInterrupt),
        UserMessageDelivery::Resend
    );
    for behavior in [
        ComposerQueueDispatchBehavior::Automatic,
        ComposerQueueDispatchBehavior::ForceNext,
        ComposerQueueDispatchBehavior::AfterCompletion,
        ComposerQueueDispatchBehavior::ExplicitSend,
    ] {
        assert_eq!(
            composer_queue_message_delivery(behavior),
            UserMessageDelivery::Prompt,
            "{behavior:?} should stay an ordinary prompt"
        );
    }
}

#[test]
fn superseded_turn_stops_counting_time_but_keeps_its_process_expanded() {
    let turn = TimelineConversationTurn {
        id: "turn:superseded".into(),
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
        complete: false,
        superseded: true,
        failed: false,
        pending_permission: false,
        item_count: 1,
        started_at_ms: 1,
        ended_at_ms: Some(7),
    };

    // A superseded turn never receives another item, so it is over for
    // display even though it has no terminal response of its own. It must
    // stop counting time, and it must keep its process visible because that
    // work is the only record of what the queued message replaced.
    assert!(timeline_turn_finished(&turn));
    assert_eq!(
        timeline_turn_duration_end(timeline_turn_finished(&turn), turn.ended_at_ms),
        Some(7)
    );
    assert!(timeline_turn_process_expanded(&turn, None));
}

#[test]
fn desktop_delete_actions_use_the_shared_trash_icon() {
    let legacy_delete_icon = ["IconName", "::Delete"].concat();

    for (name, source) in [
        ("desktop app", crate::app::app_source()),
        ("management center", include_str!("../../management.rs")),
    ] {
        assert!(
            !source.contains(&legacy_delete_icon),
            "{name} must use the shared trash icon for delete actions"
        );
    }
    assert!(crate::app::app_source().contains("icons/vibex/trash-2.svg"));
    for (name, source) in [
        (
            "management agent sources",
            include_str!("../../../../../crates/vibex-management-ui/src/agents/sources.rs"),
        ),
        (
            "management MCP",
            include_str!("../../../../../crates/vibex-management-ui/src/mcp/mod.rs"),
        ),
        (
            "management Skills",
            include_str!("../../../../../crates/vibex-management-ui/src/skills/mod.rs"),
        ),
    ] {
        assert!(
            source.contains("icons::trash()"),
            "{name} must use the shared NSH trash icon for delete actions"
        );
    }
}

#[test]
fn composer_runtime_controls_match_tauri_compact_breakpoint() {
    // The breakpoint reads the composer's own column now, so the values are
    // pane widths rather than window widths.
    assert!(composer_runtime_controls_are_compact(360.0));
    assert!(composer_runtime_controls_are_compact(860.0));
    assert!(!composer_runtime_controls_are_compact(861.0));
}

/// The surface's height is a pure function of the draft: one line is a
/// bar, each further wrapped line adds one line advance, and the growth
/// stops at the input's own row cap where the textarea starts scrolling.
#[test]
fn composer_surface_height_grows_with_the_draft_and_stops_at_the_row_cap() {
    assert_eq!(
        composer_surface_height(ComposerDensity::Slim, 1),
        COMPOSER_SLIM_SURFACE_HEIGHT
    );
    // The full box's floor is the editor's own minimum band, not two text
    // rows: the box must fit the rows it reserves, and the trailing corner
    // is shorter than that band now.
    assert_eq!(
        composer_surface_height(ComposerDensity::Full, 1),
        COMPOSER_FULL_SURFACE_MIN_HEIGHT
    );
    assert_eq!(
        composer_surface_height(ComposerDensity::Full, 2),
        COMPOSER_FULL_SURFACE_MIN_HEIGHT
    );
    assert_eq!(
        composer_surface_height(ComposerDensity::Full, 3),
        COMPOSER_FULL_SURFACE_MIN_HEIGHT,
        "three rows still fit inside the input's band"
    );
    // Four rows reach past the band, so the box is exactly the text plus
    // the row's chrome from here on: a row adds one line advance, never a
    // reserved blank line.
    let chrome = COMPOSER_INPUT_VERTICAL_PADDING
        + COMPOSER_FULL_INPUT_ROW_VERTICAL_PADDING
        + COMPOSER_FULL_CONTROL_ROW_HEIGHT
        + COMPOSER_SURFACE_HAIRLINE;
    assert_eq!(
        composer_surface_height(ComposerDensity::Full, 4),
        4.0 * COMPOSER_INPUT_LINE_HEIGHT + chrome
    );
    assert_eq!(
        composer_surface_height(ComposerDensity::Full, 5),
        5.0 * COMPOSER_INPUT_LINE_HEIGHT + chrome
    );
    assert_eq!(
        composer_surface_height(ComposerDensity::Full, 6),
        6.0 * COMPOSER_INPUT_LINE_HEIGHT + chrome
    );
    let capped = composer_surface_height(ComposerDensity::Full, COMPOSER_INPUT_MAX_ROWS);
    assert_eq!(
        capped,
        COMPOSER_INPUT_MAX_ROWS as f32 * COMPOSER_INPUT_LINE_HEIGHT + chrome
    );

    assert_eq!(
        composer_surface_height(ComposerDensity::Full, COMPOSER_INPUT_MAX_ROWS + 4),
        capped,
        "past the cap the textarea scrolls inside a fixed surface"
    );
    // Both sides are constants, so this is a compile-time fact: the bar has
    // to be shorter than the box, or the morph has nothing to glide.
    const {
        assert!(
            COMPOSER_SLIM_SURFACE_HEIGHT < ACTIVE_COMPOSER_SURFACE_MIN_HEIGHT,
            "the bar must be shorter than the box, or the morph has nothing to glide"
        );
        assert!(
            ACTIVE_COMPOSER_SURFACE_MIN_HEIGHT <= COMPOSER_FULL_SURFACE_MIN_HEIGHT,
            "the full box's floor has to cover the multi-row floor as well"
        )
    };
}

/// The bar's input width comes from the bar's own painted slot, and from
/// the pane's column plus the controls the row seats beside the text before
/// the bar has painted one — never from the density being chosen.
#[test]
fn composer_slim_input_width_is_a_property_of_the_bar_not_the_density() {
    let surface = 1152.0;
    let trigger = COMPOSER_SLIM_RUNTIME_TRIGGER_MAX_WIDTH;
    let wide = composer_slim_input_width(surface, trigger, None);
    // Minus the row's insets, hairline, five 8px gaps, the fixed controls
    // (attach 30 + expand 30 + rephrase 30 + send 32) and the widest
    // runtime chip.
    assert_eq!(
        wide,
        1152.0 - 20.0 - 2.0 - 40.0 - 122.0 - COMPOSER_RUNTIME_CHIP_MAX_WIDTH
    );
    // The estimate and the chip share one cap: drift between them is how
    // the probe wraps a line later than the painted bar.
    assert_eq!(trigger, COMPOSER_RUNTIME_CHIP_MAX_WIDTH);
    assert_eq!(
        composer_slim_runtime_control_width(false, true, false),
        COMPOSER_SLIM_RUNTIME_TRIGGER_MAX_WIDTH
    );
    // The compact chip frees the label's width for the draft.
    let compact = composer_slim_input_width(
        surface,
        composer_slim_runtime_control_width(true, true, false),
        None,
    );
    assert_eq!(compact, wide + COMPOSER_RUNTIME_CHIP_MAX_WIDTH - 32.0);
    // No runtime selection and nothing to enable: the row is just the text
    // and the four fixed controls.
    let bare = composer_slim_input_width(
        surface,
        composer_slim_runtime_control_width(false, false, false),
        None,
    );
    assert_eq!(bare, wide + COMPOSER_RUNTIME_CHIP_MAX_WIDTH);
    // An imported session's enable sentence is a control too, and it does
    // not truncate.
    let enabling = composer_slim_input_width(
        surface,
        composer_slim_runtime_control_width(false, false, true),
        None,
    );
    assert_eq!(enabling, bare - COMPOSER_SLIM_RUNTIME_ENABLE_WIDTH);
    // A sliver of a pane still leaves the probe a usable width instead of a
    // negative one.
    assert!(composer_slim_input_width(20.0, trigger, None) >= 120.0);
    // The bar's own painted slot wins over every estimate, because it is
    // the width the input will actually wrap at — the estimate was a few
    // pixels wide, and a draft at the boundary wrapped inside the bar.
    assert_eq!(
        composer_slim_input_width(surface, trigger, Some((surface, 424.0))),
        424.0
    );
    // A measurement from another surface width belongs to a layout that no
    // longer exists: a resize has to re-estimate, not wrap at the old
    // column.
    assert_eq!(
        composer_slim_input_width(surface, trigger, Some((surface + 64.0, 424.0))),
        wide
    );
    // The measured width is trusted even when it is narrower than the
    // estimate's floor: the bar's own layout is the truth.
    assert_eq!(
        composer_slim_input_width(surface, trigger, Some((surface, 80.0))),
        80.0
    );
}

/// The density probe wraps at the width the bar's own input painted.
///
/// The estimate from the row's fixed widths was a few pixels wide at the
/// wrap boundary, so a draft the probe called one line wrapped inside the
/// painted bar. The bar therefore measures its own input slot, and the
/// probe prefers that figure. The measurement is recorded only while the
/// surface IS the bar: the full box's input is wider, and feeding it back
/// would flip the density to the bar and back on every frame.
#[test]
fn composer_density_wraps_at_the_bar_width_that_was_painted() {
    let source = crate::app::app_source();
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("the composer renderer should remain inspectable");
    assert!(composer.contains("self.composer_geometry.slim_input_width,"));
    assert!(composer.contains("let input_is_slim = composer_is_slim;"));
    assert!(composer.contains("if input_is_slim {"));
    assert!(composer.contains("geometry.slim_input_width ="));

    let helper = source
        .split_once("fn composer_slim_input_width(")
        .and_then(|(_, tail)| {
            tail.split_once("\n/// The width the slim row's run-configuration control")
        })
        .map(|(body, _)| body)
        .expect("the bar width helper should remain inspectable");
    assert!(helper.contains("measured: Option<(f32, f32)>"));
    assert!(helper.contains("(measured_surface_width - surface_width).abs() <= 0.5"));
    assert!(helper.contains("return input_width;"));
}

/// The reported failure: a draft that wraps to two rows on the slim bar's
/// input but fits one row on the full box's wider input made the density
/// flip on every frame. The probe answers at the bar's width regardless of
/// which density is painted, so the decision is a fixed point.
#[gpui::test]
fn composer_density_does_not_oscillate_at_the_wrap_boundary(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let input_slot: Rc<RefCell<Option<Entity<TextareaState>>>> = Rc::new(RefCell::new(None));
    let stored = input_slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8));
        *stored.borrow_mut() = Some(input.clone());
        let probe = cx.new(|_| ComposerTokenProbe {
            input,
            agent_identity: None,
        });
        gpui_component::Root::new(probe, window, cx)
    });
    let input = input_slot
        .borrow()
        .clone()
        .expect("the probe owns its input");
    // The probe window lays the textarea out at 160px; a draft of this
    // length wraps there but fits the wider box the full density gives.
    let draft = "a draft that sits right at the wrap boundary of the bar";
    cx.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value(draft, window, cx));
        let _ = window.draw(cx);
    });
    let (font, font_size) = cx.update(|window, _| {
        (
            window.text_style().font(),
            f32::from(window.rem_size()) * 0.875,
        )
    });
    // The bar's input is narrow (the probe window's own 160px column);
    // the full box's input is much wider. The live map wraps at 160px.
    let slim_width = 160.0;
    let full_width = 600.0;
    let mut probe = None;
    let rows_at_bar_width = cx.update(|_, cx| {
        composer_draft_wrapped_rows(
            &mut probe,
            &input,
            draft,
            slim_width,
            (font.clone(), font_size),
            &[],
            cx,
        )
    });
    assert!(
        rows_at_bar_width >= 2,
        "the fixture draft must wrap on the bar's width: {rows_at_bar_width}"
    );
    // Whatever density is painted next — even one whose own input fits the
    // draft on a single row — the probe keeps answering at the bar's width.
    let rows_again = cx.update(|_, cx| {
        composer_draft_wrapped_rows(
            &mut probe,
            &input,
            draft,
            slim_width,
            (font.clone(), font_size),
            &[],
            cx,
        )
    });
    assert_eq!(rows_again, rows_at_bar_width);
    assert_eq!(
        composer_density(rows_again, false, true, false),
        ComposerDensity::Full,
        "a draft that wraps on the bar stays in the box"
    );
    // The full box's own width would call it one line — reading THAT is
    // what used to flip the density back to the bar.
    let rows_at_box_width = cx.update(|_, cx| {
        composer_draft_wrapped_rows(
            &mut probe,
            &input,
            draft,
            full_width,
            (font.clone(), font_size),
            &[],
            cx,
        )
    });
    assert_eq!(rows_at_box_width, 1);
    // And back at the bar's width the answer returns to two: the probe
    // tracks the width it is asked about, never the painted layout.
    let rows_back = cx.update(|_, cx| {
        composer_draft_wrapped_rows(
            &mut probe,
            &input,
            draft,
            slim_width,
            (font, font_size),
            &[],
            cx,
        )
    });
    assert_eq!(rows_back, rows_at_bar_width);
    // A short draft is one row at the bar's width and keeps the bar.
    let short = "hi";
    let short_rows = cx.update(|window, cx| {
        composer_draft_wrapped_rows(
            &mut probe,
            &input,
            short,
            slim_width,
            (window.text_style().font(), font_size),
            &[],
            cx,
        )
    });
    assert_eq!(short_rows, 1);
    assert_eq!(
        composer_density(short_rows, false, true, false),
        ComposerDensity::Slim
    );
}

/// Inline tokens (`@file`, `@agent`) must not cause `Slim <-> Full`
/// oscillation at the wrap boundary.
///
/// Falling back to the live textarea's `display_map().wrap_row_count()`
/// meant a token-bearing draft wrapped to 2 rows in the narrow slim bar,
/// switched to the wider full box, unwrapped to 1 row there, and flipped
/// back to slim on the next frame forever.
#[gpui::test]
fn composer_density_does_not_oscillate_with_inline_tokens(cx: &mut TestAppContext) {
    struct ResizableTokenProbe {
        input: Entity<TextareaState>,
        width: f32,
        agents: Vec<(String, String)>,
    }

    impl Render for ResizableTokenProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let agents = self.agents.clone();
            div().w(px(self.width)).h(px(240.0)).child(
                Textarea::new(&self.input)
                    .appearance(false)
                    .size_full()
                    .token(move |context, _, cx| {
                        render_composer_inline_token(context, &agents, &[], None, cx)
                    }),
            )
        }
    }

    cx.update(gpui_component::init);
    let slim_width = 180.0;
    let full_width = 640.0;
    let agents = vec![("Claude Code".to_string(), "claude Claude Code".to_string())];
    let input_slot: Rc<RefCell<Option<Entity<TextareaState>>>> = Rc::new(RefCell::new(None));
    let view_slot: Rc<RefCell<Option<Entity<ResizableTokenProbe>>>> = Rc::new(RefCell::new(None));
    let stored_input = input_slot.clone();
    let stored_view = view_slot.clone();
    let view_agents = agents.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 8));
        *stored_input.borrow_mut() = Some(input.clone());
        let probe = cx.new(|_| ResizableTokenProbe {
            input,
            width: slim_width,
            agents: view_agents,
        });
        *stored_view.borrow_mut() = Some(probe.clone());
        gpui_component::Root::new(probe, window, cx)
    });
    let input = input_slot.borrow().clone().expect("probe owns its input");
    let view = view_slot.borrow().clone().expect("probe view exists");
    let (font, font_size) = cx.update(|window, _| {
        (
            window.text_style().font(),
            f32::from(window.rem_size()) * 0.875,
        )
    });

    let cases = [
        (
            "file token",
            "@apps/desktop/src/app.rs check this wrap boundary",
            0..24,
            InlineToken::new(
                "reference:file:apps/desktop/src/app.rs",
                "@apps/desktop/src/app.rs",
            )
            .with_label("@app.rs"),
        ),
        (
            "agent collaborator token",
            "@Claude Code please inspect the wrap boundary",
            0..12,
            InlineToken::new("reference:agent:claude:sha256:test", "@Claude Code")
                .with_label("@Claude Code"),
        ),
    ];

    let mut probe = None;
    for (name, text, token_range, token) in cases {
        let content = InputContent::new(text)
            .with_token(token_range, token)
            .expect("token span should be valid");
        // 1. Lay out at the narrow slim width: the live textarea wraps to 2+ rows.
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.width = slim_width;
                cx.notify();
            });
            input.update(cx, |input, cx| input.set_value(content, window, cx));
            let _ = window.draw(cx);
        });
        let live_slim_rows = cx.update(|_, cx| input.read(cx).display_map().wrap_row_count());
        assert!(
            live_slim_rows >= 2,
            "{name} must wrap on the narrow slim width: {live_slim_rows}"
        );
        let rows_while_slim = cx.update(|_, cx| {
            composer_draft_wrapped_rows(
                &mut probe,
                &input,
                text,
                slim_width,
                (font.clone(), font_size),
                &agents,
                cx,
            )
        });
        assert!(
            rows_while_slim >= 2,
            "{name} density probe should ask for Full when slim wraps: {rows_while_slim}"
        );
        assert_eq!(
            composer_density(rows_while_slim, false, true, false),
            ComposerDensity::Full
        );

        // 2. Now lay out the exact same textarea at the wider Full width:
        //    the live display map unwraps to 1 row, which previously flipped
        //    density back to Slim on the next frame.
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.width = full_width;
                cx.notify();
            });
            let _ = window.draw(cx);
        });
        let live_full_rows = cx.update(|_, cx| input.read(cx).display_map().wrap_row_count());
        assert_eq!(
            live_full_rows, 1,
            "{name} must unwrap to one live row in Full so the regression is exercised"
        );
        let rows_while_full = cx.update(|_, cx| {
            composer_draft_wrapped_rows(
                &mut probe,
                &input,
                text,
                slim_width,
                (font.clone(), font_size),
                &agents,
                cx,
            )
        });
        assert_eq!(
            rows_while_full, rows_while_slim,
            "{name} probe answer must stay invariant across Slim -> Full layout"
        );
        assert_eq!(
            composer_density(rows_while_full, false, true, false),
            ComposerDensity::Full,
            "{name} must stay in Full instead of bouncing back to Slim"
        );
    }

    // 3. A short token draft that fits on one slim row returns to Slim.
    let short_text = "@a hi";
    let short_content = InputContent::new(short_text)
        .with_token(
            0..2,
            InlineToken::new("reference:file:a", "@a").with_label("@a"),
        )
        .expect("short token span should be valid");
    cx.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value(short_content, window, cx));
        let _ = window.draw(cx);
    });
    let short_rows = cx.update(|_, cx| {
        composer_draft_wrapped_rows(
            &mut probe,
            &input,
            short_text,
            slim_width,
            (font.clone(), font_size),
            &agents,
            cx,
        )
    });
    assert_eq!(short_rows, 1);
    assert_eq!(
        composer_density(short_rows, false, true, false),
        ComposerDensity::Slim
    );

    // 4. A trailing newline after a token still counts as two rows (Full).
    let newline_text = "@a\n";
    let newline_content = InputContent::new(newline_text)
        .with_token(
            0..2,
            InlineToken::new("reference:file:a", "@a").with_label("@a"),
        )
        .expect("newline token span should be valid");
    cx.update(|window, cx| {
        input.update(cx, |input, cx| input.set_value(newline_content, window, cx));
        let _ = window.draw(cx);
    });
    let newline_rows = cx.update(|_, cx| {
        composer_draft_wrapped_rows(
            &mut probe,
            &input,
            newline_text,
            slim_width,
            (font, font_size),
            &agents,
            cx,
        )
    });
    assert_eq!(newline_rows, 2);
    assert_eq!(
        composer_density(newline_rows, false, true, false),
        ComposerDensity::Full
    );
}

/// A notice row above the Composer must not stretch it.
///
/// The continuation prompt, the generation status, the plan, the goal, the
/// collaboration bar and the queued messages are siblings of the surface,
/// not rows of it. Folding them into the density decision made a blank
/// draft render the full box — with an empty textarea and a reserved band
/// under it — for as long as the plan or the notice was up.
#[test]
fn composer_notices_do_not_force_the_full_box() {
    assert_eq!(
        composer_density(1, true, true, false),
        ComposerDensity::Slim,
        "a blank draft keeps the bar even with rows above it"
    );
    let source = crate::app::app_source();
    let call = source
        .split_once("let composer_density = composer_density(")
        .and_then(|(_, tail)| tail.split_once(");"))
        .map(|(body, _)| body)
        .expect("the density call should remain inspectable");
    for inside in [
        "composer_density_rows",
        "composer_draft_is_empty",
        "composer_attachments",
        "composer_expanded",
    ] {
        assert!(call.contains(inside), "the density reads {inside}");
    }
    for outside in [
        "continuation_available",
        "composer_plan",
        "composer_goal",
        "composer_collaboration",
        "composer_queue",
        "generation_status",
        "failover",
        "agent_error",
        "composer_extension_visible",
    ] {
        assert!(
            !call.contains(outside),
            "{outside} lives above the surface and must not choose its density"
        );
    }
}

/// A newline is a row, not an empty draft.
///
/// The density used to treat a whitespace-only draft as empty, so pressing
/// Enter in the one-line bar added rows that the bar cannot show: the
/// surface stayed 46px and the controls were pushed down inside it. The
/// empty case is a draft with no characters at all, and a newline asks for
/// the full box like any other second row.
#[test]
fn a_draft_of_newlines_asks_for_the_full_box() {
    assert_eq!(
        composer_density(2, false, true, false),
        ComposerDensity::Full,
        "a second row — even a blank one — is a second row"
    );
    let source = crate::app::app_source();
    assert!(source.contains("let composer_draft_is_empty = composer_draft.is_empty();"));
    // Built at runtime so this assertion's own text is not the needle it
    // finds in the file.
    let trimming = format!(
        "let composer_draft_is_empty = composer_draft.{}.is_empty();",
        "trim()"
    );
    assert!(!source.contains(&trimming));
}

/// Clearing or shortening a multiline draft must collapse the box back to
/// the one-line bar.
///
/// In the full box the textarea fills a fixed-height band (`h_full`), so
/// deleting lines leaves its measured bounds unchanged and its `on_prepaint`
/// hook never fires a repaint. Notifying the session's `ComposerView` on
/// `InputEvent::Change` lets density, height and the send gate follow every
/// edit without rebuilding the rest of the workbench.
#[test]
fn composer_edits_repaint_the_composer_view_so_deleting_text_collapses_back_to_slim() {
    let source = crate::app::app_source();
    let change_branch = source
        .split_once("fn subscribe_composer_input(")
        .and_then(|(_, tail)| tail.split_once("InputEvent::Change => {"))
        .and_then(|(_, tail)| tail.split_once("InputEvent::PressEnter { secondary, shift }"))
        .map(|(body, _)| body)
        .expect("composer input Change branch should remain inspectable");
    assert!(
        change_branch.contains("this.notify_composer_view(target_session, cx);"),
        "typing or deleting in the composer must repaint its ComposerView boundary"
    );
    let notify_helper = source
        .split_once("    fn notify_composer_view(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Repaints the surfaces"))
        .map(|(body, _)| body)
        .expect("notify_composer_view helper should remain inspectable");
    assert!(notify_helper.contains("self.composer_views.get(&key)"));
    assert!(notify_helper.contains("view.update(cx, |_, cx| cx.notify());"));
}

/// Deleting an inline attachment marker must let the composer return to
/// the slim bar and disable sending even while the attachment metadata is
/// retained in `composer_attachments` for textarea undo.
#[test]
fn deleted_inline_attachments_retained_for_undo_do_not_pin_the_full_box() {
    let source = crate::app::app_source();
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert!(
        composer.contains("attachment.range_in(composer_draft.as_str()).is_some()"),
        "composer must test whether any inline attachment marker still exists in the draft"
    );
    assert!(
        composer.contains("composer_attachments_empty,"),
        "composer_density must read active inline attachments, not the undo-retained vec length"
    );
    assert!(
        !composer.contains("self.composer_attachments.is_empty()"),
        "render_composer must not treat undo-retained attachment metadata as active content"
    );
}

/// The line under the surface carries the session's instruments.
///
/// Neither density keeps the clock, the terminal or the usage ring inside
/// the box: the slim bar seats attach and expand beside the text, the full
/// box seats expand in the corner and attach on its control row, and the
/// three session instruments read left to right on the footer — schedule,
/// terminal, usage.
#[test]
fn the_footer_carries_the_session_instruments() {
    let source = crate::app::app_source();
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    let attach = composer
        .find("Button::new(\"choose-composer-attachments\")")
        .expect("the slim row should seat attach");
    let expand = composer
        .find("Button::new(\"toggle-composer-expanded\")")
        .expect("the slim row should seat expand");
    let cascade = composer
        .find(".children(runtime_controls_cascade.take())")
        .expect("the run configuration should stay in the bar");
    let send = composer
        .find(".children(primary_action.take())")
        .expect("the send action should stay in the bar");
    // The slim row reads left to right: attach, expand, run configuration,
    // send — the input takes everything else.
    assert!(attach < expand);
    assert!(expand < cascade);
    assert!(cascade < send);
    // The old fold-menu and its schedule anchor are gone. The needles are
    // built at runtime so this test does not match its own text.
    let retired_menu = format!("render_composer_{}(", "more_menu");
    let retired_anchor = format!("render_message_schedule_{}(", "anchor");
    assert!(!source.contains(&retired_menu));
    assert!(!source.contains(&retired_anchor));

    let footer = source
        .split_once("    fn render_composer_footer(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Renders the composer of the borrowed view.")
        })
        .map(|(body, _)| body)
        .expect("the footer should remain inspectable");
    let clock = footer
        .find("render_message_schedule_button_sized(")
        .expect("the footer should carry the schedule");
    let terminal = footer
        .find("render_composer_terminal_menu(")
        .expect("the footer should carry the terminal");
    let usage = footer
        .find("Button::new(\"open-session-usage\")")
        .expect("the footer should carry the usage ring");
    assert!(clock < terminal);
    assert!(terminal < usage);
    // The left half names the session: the Agent's mark, then the project.
    assert!(footer.contains("agent_brand_icon("));
    assert!(footer.contains("project_display_name(locale, project)"));
}

/// The clock's tooltip loses its dangling ellipsis, and the terminal's
/// tooltip speaks the reader's language.
#[test]
fn composer_tooltips_are_complete_and_localized() {
    let schedule = include_str!("../../message_schedule.rs");
    assert!(
        !schedule.contains("定时发送…") && !schedule.contains("Schedule message…"),
        "the clock tooltip must not trail off"
    );
    assert!(schedule.contains("locale::text(\"Schedule message\", \"定时发送\", \"定時傳送\")"));

    let source = crate::app::app_source();
    let terminal = source
        .split_once("    fn composer_terminal_action_label(&self)")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_terminal_menu("))
        .map(|(body, _)| body)
        .expect("the terminal label should remain inspectable");
    assert!(
        terminal.matches("locale::text(").count() >= 4,
        "every terminal action names itself through the locale"
    );
    for localized in [
        "新建输入框终端",
        "隐藏终端面板",
        "显示终端面板",
        "切换到终端模式",
    ] {
        assert!(terminal.contains(localized), "missing {localized}");
    }
}

/// A long provider/model name truncates itself and keeps the thinking
/// depth: the two parts of the run-configuration trigger are separate
/// elements, not one string.
#[test]
fn the_run_configuration_trigger_keeps_the_thinking_depth_visible() {
    let source = crate::app::app_source();
    let cascade = source
        .split_once("    fn render_composer_runtime_cascade(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_runtime_options("))
        .map(|(body, _)| body)
        .expect("the cascade should remain inspectable");
    assert!(cascade.contains("runtime_selector_dropdown_content_parts("));
    assert!(cascade.contains("effort_label"));
    // The chip names the same `supplier/model` pair the home page's chip
    // and the panel's rows do: two Providers can serve one model name, and
    // a bare model left the reader guessing which one a turn would run as.
    assert!(cascade.contains("runtime_provider_model_label("));
    assert!(!cascade.contains("let trigger_model_label = runtime_model_label("));

    let parts = source
        .split_once("fn runtime_selector_dropdown_content_parts(")
        .and_then(|(_, tail)| tail.split_once("\nfn runtime_profile_count_label("))
        .map(|(body, _)| body)
        .expect("the two-part label should remain inspectable");
    assert!(parts.contains("has_suffix"));
    assert!(parts.contains("max_w(px(COMPOSER_RUNTIME_CHIP_CONTENT_MAX_WIDTH))"));
    // The name shrinks and truncates; the depth and the chevron keep their
    // width instead of being clipped off the end of the chip.
    assert!(parts.contains(".child(div().min_w_0().truncate().child(selected_label))"));
    assert!(parts.contains(
        ".when_some(suffix, |this, suffix| {\n                this.child(\n                    div()\n                        .flex_none()"
    ));
}

#[test]
fn runtime_menu_height_does_not_follow_its_content() {
    // Switching Agent or typing a query must never resize the panel, so
    // both cascades ask for the full cap and let the list scroll inside.
    let source = crate::app::app_source();
    let new_session = source
        .split_once("    fn render_new_session_runtime_cascade(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_panel("))
        .map(|(body, _)| body)
        .expect("new-session runtime cascade should remain inspectable");
    let composer = source
        .split_once("    fn render_composer_runtime_cascade(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_runtime_options("))
        .map(|(body, _)| body)
        .expect("current-session runtime cascade should remain inspectable");

    assert!(
        !new_session.contains("menu_content_height") && !composer.contains("menu_content_height"),
        "the popover height must not be derived from the filtered content"
    );
    assert!(
        new_session.contains(
            "NEW_SESSION_RUNTIME_MENU_MAX_HEIGHT,\n            NEW_SESSION_RUNTIME_MENU_MAX_HEIGHT,"
        ),
        "the new-session popover must ask for its full cap up front"
    );
    assert!(
        composer.contains("menu_max_height,\n            menu_max_height,"),
        "the composer popover must ask for its full cap up front"
    );
}

#[test]
fn default_reasoning_effort_prefers_the_named_level_then_the_shallowest() {
    let agent = AgentId::parse("claude").expect("agent id");
    let ladder = |values: &[&str]| {
        values
            .iter()
            .map(|value| RuntimeCascadeChoice {
                value: (*value).to_string(),
                label: (*value).to_string(),
                selection: SessionRuntimeSelection {
                    agent_id: agent.clone(),
                    auth_source: RuntimeAuthSource::agent_account(
                        vibex_core::AgentAuthContextId::parse("agent_auth_context_test")
                            .expect("auth context id"),
                    ),
                    model: RuntimeModelSelection::AgentDefault,
                    reasoning_effort: None,
                    mode_id: None,
                    config_values: BTreeMap::new(),
                },
            })
            .collect::<Vec<_>>()
    };
    // The catalog sorts shallow→deep, so the first entry is the cheapest
    // rather than the default; a named level wins when one is present.
    assert_eq!(
        runtime_default_reasoning_effort(&ladder(&["minimal", "low", "medium", "high"])),
        Some("high".to_string())
    );
    assert_eq!(
        runtime_default_reasoning_effort(&ladder(&["low", "high", "xhigh"])),
        Some("xhigh".to_string())
    );
    assert_eq!(
        runtime_default_reasoning_effort(&ladder(&["minimal", "low"])),
        Some("minimal".to_string())
    );
    assert_eq!(runtime_default_reasoning_effort(&[]), None);
}

#[test]
fn model_search_ranks_prefix_before_substring_before_provider() {
    // Prefix beats substring so typing `glm` puts `GLM-5.2` above
    // `Turbo-GLM`; a provider-name hit ranks last but still matches, and
    // an empty query matches everything at the neutral rank.
    assert_eq!(
        runtime_model_search_rank("", "GLM-5.2", "anthropic"),
        Some(1)
    );
    assert_eq!(
        runtime_model_search_rank("glm", "GLM-5.2", "anthropic"),
        Some(0)
    );
    assert_eq!(
        runtime_model_search_rank("glm", "Turbo-GLM", "anthropic"),
        Some(1)
    );
    assert_eq!(
        runtime_model_search_rank("anthropic", "GLM-5.2", "anthropic"),
        Some(2)
    );
    assert_eq!(
        runtime_model_search_rank("nope", "GLM-5.2", "anthropic"),
        None
    );
    // The haystack is lowercased; the query arrives already normalized.
    assert_eq!(
        runtime_model_search_rank("anthropic", "glm", "Anthropic"),
        Some(2)
    );
}

#[test]
fn new_session_project_menu_uses_content_height_until_its_cap() {
    // The chrome carries both fixed rows a project list cannot express:
    // the temporary session and the directory picker.
    assert_eq!(new_session_project_menu_height(0), 172.0);
    assert_eq!(new_session_project_menu_height(3), 228.0);
    assert_eq!(new_session_project_menu_height(20), 360.0);
}

#[test]
fn new_session_project_menu_keeps_the_temporary_session_row_fixed() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn show_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session panel should remain inspectable");
    // The row is fixed because it is rendered outside the scrolling
    // results: a search that matches no project must not hide the answer
    // that needs no project.
    let results = panel
        .split_once("        let project_results =")
        .and_then(|(_, tail)| tail.split_once("        let project_menu_open ="))
        .map(|(body, _)| body)
        .expect("the project results region should remain inspectable");
    assert!(
        !results.contains("new-session-temporary-session"),
        "the temporary row must sit outside the scrolling project results"
    );
    let temporary_row = panel
        .find("Button::new(\"new-session-temporary-session\")")
        .expect("the project menu should offer a session without a project");
    let directory_picker = panel
        .find("Button::new(\"new-session-choose-project-directory\")")
        .expect("the directory picker should keep its row");
    let divider = panel
        .find(".child(\n                div()\n                    .mx(px(-4.0))")
        .expect("the divider should separate the answers from the picker");
    assert!(
        temporary_row < divider && divider < directory_picker,
        "the temporary row is an answer, so it stays above the divider"
    );
    assert!(
        panel.contains(".selected(active_project_id.is_none())"),
        "the row must show that it is the current answer"
    );
    assert!(
        panel.contains("WorkspaceTemporarySessionRoot"),
        "the row reads the authority's own capability before offering itself"
    );

    // Choosing it forgets the project rather than inventing a path: the
    // authority resolves the temporary root at submission time.
    let handler = source
        .split_once("    fn choose_temporary_new_session(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Opens the new-session page on the project or Worktree")
        })
        .map(|(body, _)| body)
        .expect("the temporary-session choice should remain inspectable");
    assert!(handler.contains("self.new_session_workspace.clear("));
    assert!(handler.contains("self.new_session_eligibility_task = None;"));
    assert!(handler.contains("self.new_session_eligibility_error = None;"));
    assert!(!handler.contains("workspace_root"));

    // A glyph that is not in the bundle resolves to nothing, so the box the
    // row borrows from the phone's own temporary row has to be loadable.
    assert!(panel.contains("sidebar_icon(\"icons/vibex/box.svg\")"));
    use gpui::AssetSource as _;
    let path = "icons/vibex/box.svg";
    assert!(
        crate::assets::VibexAssets
            .load(path)
            .expect("asset lookup should not fail")
            .is_some(),
        "the temporary row asks for {path}, which is not in the asset bundle"
    );
}

#[test]
fn new_session_project_menu_placement_stays_attached_to_its_trigger() {
    let near_top = Bounds {
        origin: gpui::Point {
            x: px(100.0),
            y: px(120.0),
        },
        size: Size {
            width: px(224.0),
            height: px(32.0),
        },
    };
    let near_bottom = Bounds {
        origin: gpui::Point {
            x: px(100.0),
            y: px(760.0),
        },
        size: Size {
            width: px(224.0),
            height: px(32.0),
        },
    };
    assert_eq!(
        composer_runtime_menu_placement(
            Some(near_top),
            900.0,
            new_session_project_menu_height(3),
            NEW_SESSION_PROJECT_MENU_MAX_HEIGHT,
        )
        .anchor,
        Anchor::TopRight
    );
    assert_eq!(
        composer_runtime_menu_placement(
            Some(near_bottom),
            900.0,
            new_session_project_menu_height(20),
            NEW_SESSION_PROJECT_MENU_MAX_HEIGHT,
        )
        .anchor,
        Anchor::BottomRight
    );
}

/// The provider menu opens on the same configuration its trigger shows.
///
/// Both used to resolve their own subject: the trigger took the cascade's
/// selection, the menu re-read the session's. A chip being tuned then showed
/// one configuration and listed another Agent's providers, and choosing from
/// that list wrote a selection for the wrong Agent. This pins the single
/// source so the two cannot drift apart again.
#[test]
fn the_provider_menu_opens_on_the_configuration_its_trigger_shows() {
    let source = crate::app::app_source();
    let opener = source
        .split_once("    fn set_composer_runtime_menu_open(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_new_session_runtime_menu_open("))
        .map(|(body, _)| body)
        .expect("the composer runtime menu opener should remain inspectable");
    assert!(
        opener.contains("self.composer_runtime_selection(cx)"),
        "the menu must take its subject from the same place the trigger does"
    );
    assert!(
        !opener.contains("self.selected_runtime_selection()"),
        "reading the session here listed the session's Agent's providers"
    );

    let new_session_opener = source
        .split_once("    fn set_new_session_runtime_menu_open(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_runtime_choice_menu_open("))
        .map(|(body, _)| body)
        .expect("the new-session menu opener should remain inspectable");
    assert!(
        new_session_opener.contains("composer_runtime_selection_for(ComposerTarget::NewSession"),
        "the new-session menu must open on its own composer's subject"
    );
    assert!(
        !new_session_opener.contains("self.new_session_runtime_selection"),
        "reading the page's selection here listed the page's Agent's providers"
    );

    // The new-session cascade must list the Agent it is rendering, not the
    // page's, or a chip's providers are unreachable from it.
    let cascade = source
        .split_once("    fn render_new_session_runtime_cascade(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_runtime_cascade("))
        .map(|(body, _)| body)
        .expect("the new-session cascade should remain inspectable");
    assert!(
        cascade.contains("selection\n            .as_ref()\n            .map(|selection| selection.agent_id.clone())"),
        "the cascade must derive its Agent from the selection it renders"
    );
}

#[test]
fn runtime_menu_opens_below_the_trigger_and_stays_attached() {
    let trigger_bounds = Bounds {
        origin: gpui::Point {
            x: px(100.0),
            y: px(420.0),
        },
        size: Size {
            width: px(224.0),
            height: px(32.0),
        },
    };
    assert_eq!(
        composer_runtime_menu_placement(Some(trigger_bounds), 947.0, 448.0, 360.0),
        RuntimeMenuPlacement {
            anchor: Anchor::TopRight,
            height: 360.0,
            trigger_offset: 4.0,
        }
    );
}

#[test]
fn runtime_menu_opens_above_the_trigger_and_uses_available_height() {
    let near_bottom = Bounds {
        origin: gpui::Point {
            x: px(100.0),
            y: px(820.0),
        },
        size: Size {
            width: px(224.0),
            height: px(32.0),
        },
    };
    let middle_trigger = Bounds {
        origin: gpui::Point {
            x: px(100.0),
            y: px(320.0),
        },
        size: Size {
            width: px(224.0),
            height: px(32.0),
        },
    };
    assert_eq!(
        composer_runtime_menu_placement(Some(near_bottom), 900.0, 448.0, 360.0),
        RuntimeMenuPlacement {
            anchor: Anchor::BottomRight,
            height: 360.0,
            trigger_offset: 4.0,
        }
    );
    assert_eq!(
        composer_runtime_menu_placement(Some(middle_trigger), 500.0, 448.0, 360.0),
        RuntimeMenuPlacement {
            anchor: Anchor::BottomRight,
            height: 308.0,
            trigger_offset: 4.0,
        }
    );
}

#[test]
fn composer_suggestion_menu_stays_attached_above_the_composer_surface() {
    let viewport_height = 900.0;
    for phrase_layout in [false, true] {
        let row_height = composer_suggestion_row_height(phrase_layout);
        let footer_height = if phrase_layout {
            COMPOSER_SUGGESTION_MENU_FOOTER_HEIGHT
        } else {
            0.0
        };
        // A phrase list is taller per row, so it reaches the menu's own cap
        // with fewer rows than a command list does.
        for row_count in [0, 1, 4] {
            let surface_bounds = Bounds {
                origin: gpui::Point {
                    x: px(120.0),
                    y: px(780.0),
                },
                size: Size {
                    width: px(680.0),
                    height: px(96.0),
                },
            };
            let placement = composer_suggestion_menu_placement(
                surface_bounds,
                Some((860.0, 22.0)),
                viewport_height,
                row_count,
                row_height,
                footer_height,
            );

            let ComposerSuggestionMenuAnchor::AboveSurface { bottom_offset } = placement.anchor
            else {
                panic!("a composer with room above it keeps the popup above");
            };
            let menu_bottom = viewport_height - bottom_offset;
            let gap = f32::from(surface_bounds.origin.y) - menu_bottom;
            assert_eq!(gap, COMPOSER_SUGGESTION_MENU_TRIGGER_GAP);
            assert_eq!(
                placement.max_height,
                composer_suggestion_menu_height(row_count, row_height, footer_height)
            );
        }
    }
}

/// A fullscreen composer starts at the window's top, leaving no room above
/// it for the popup. It must open from the caret instead of collapsing to
/// the height of its own header.
#[test]
fn fullscreen_composer_opens_the_suggestion_menu_below_the_caret() {
    let surface_bounds = Bounds {
        origin: gpui::Point {
            x: px(12.0),
            y: px(56.0),
        },
        size: Size {
            width: px(720.0),
            height: px(900.0),
        },
    };
    let caret_top = 74.0;
    let line_height = 22.0;
    let placement = composer_suggestion_menu_placement(
        surface_bounds,
        Some((caret_top, line_height)),
        1000.0,
        4,
        COMPOSER_SUGGESTION_MENU_ROW_HEIGHT,
        0.0,
    );
    assert_eq!(
        placement.anchor,
        ComposerSuggestionMenuAnchor::BelowAnchor {
            top_offset: caret_top + line_height + COMPOSER_SUGGESTION_MENU_TRIGGER_GAP
        }
    );
    assert_eq!(
        placement.max_height,
        composer_suggestion_menu_height(4, COMPOSER_SUGGESTION_MENU_ROW_HEIGHT, 0.0)
    );
    // The list gets the rows it asked for, not the sliver the old
    // above-the-surface anchor left once it was clamped to the window top.
    assert!(
        placement.max_height
            > COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT + COMPOSER_SUGGESTION_MENU_ROW_HEIGHT
    );
}

/// A caret near the window's bottom has no room beneath it, so the popup
/// flips above the caret rather than being clamped against the window edge.
#[test]
fn fullscreen_composer_flips_the_suggestion_menu_above_a_low_caret() {
    let surface_bounds = Bounds {
        origin: gpui::Point {
            x: px(12.0),
            y: px(56.0),
        },
        size: Size {
            width: px(720.0),
            height: px(900.0),
        },
    };
    let viewport_height = 1000.0;
    let caret_top = 940.0;
    let line_height = 22.0;
    let placement = composer_suggestion_menu_placement(
        surface_bounds,
        Some((caret_top, line_height)),
        viewport_height,
        4,
        COMPOSER_SUGGESTION_MENU_ROW_HEIGHT,
        0.0,
    );
    let ComposerSuggestionMenuAnchor::AboveCaret { bottom_offset } = placement.anchor else {
        panic!("a caret near the bottom flips the popup above itself");
    };
    assert_eq!(
        bottom_offset,
        viewport_height - caret_top + COMPOSER_SUGGESTION_MENU_TRIGGER_GAP
    );
    assert!(viewport_height - bottom_offset <= caret_top);
    assert_eq!(
        placement.max_height,
        composer_suggestion_menu_height(4, COMPOSER_SUGGESTION_MENU_ROW_HEIGHT, 0.0)
    );
}

/// The first frame after mounting has no caret geometry yet; the popup
/// still opens inside the fullscreen composer instead of collapsing.
#[test]
fn fullscreen_composer_opens_below_the_surface_top_without_caret_geometry() {
    let surface_bounds = Bounds {
        origin: gpui::Point {
            x: px(12.0),
            y: px(56.0),
        },
        size: Size {
            width: px(720.0),
            height: px(900.0),
        },
    };
    let placement = composer_suggestion_menu_placement(
        surface_bounds,
        None,
        1000.0,
        4,
        COMPOSER_SUGGESTION_MENU_ROW_HEIGHT,
        0.0,
    );
    assert_eq!(
        placement.anchor,
        ComposerSuggestionMenuAnchor::BelowAnchor {
            top_offset: 56.0 + COMPOSER_SUGGESTION_MENU_TRIGGER_GAP
        }
    );
    assert_eq!(
        placement.max_height,
        composer_suggestion_menu_height(4, COMPOSER_SUGGESTION_MENU_ROW_HEIGHT, 0.0)
    );
}

/// The list is only as tall as the popup minus its chrome, so a height that
/// forgets the footer hands the list less room than its rows need — which is
/// exactly how a quick phrase row ended up cut in half.
#[test]
fn composer_suggestion_menu_height_fits_its_own_rows_and_footer() {
    for (row_count, phrase_layout) in [(0, true), (1, true), (3, true), (1, false), (5, false)] {
        let row_height = composer_suggestion_row_height(phrase_layout);
        let footer_height = if phrase_layout {
            COMPOSER_SUGGESTION_MENU_FOOTER_HEIGHT
        } else {
            0.0
        };
        let menu_height = composer_suggestion_menu_height(row_count, row_height, footer_height);
        let list_height = menu_height - COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT - footer_height;
        let list_content = if row_count == 0 {
            COMPOSER_SUGGESTION_MENU_EMPTY_HEIGHT
                - COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT
                - COMPOSER_SUGGESTION_MENU_VERTICAL_PADDING
        } else {
            COMPOSER_SUGGESTION_MENU_VERTICAL_PADDING + row_height * row_count as f32
        };
        assert!(
            list_height >= list_content,
            "{row_count} row(s) at {row_height}px need {list_content}px but the list got {list_height}px"
        );
    }
}

#[test]
fn composer_suggestion_menu_measures_a_phrase_row_as_two_lines() {
    // One command row and one phrase row must be estimated from their own
    // height, or the phrase tab would reserve too little room and scroll
    // its own last row out of the popup.
    assert_eq!(
        composer_suggestion_row_height(false),
        COMPOSER_SUGGESTION_MENU_ROW_HEIGHT
    );
    assert_eq!(
        composer_suggestion_row_height(true),
        COMPOSER_SUGGESTION_MENU_PHRASE_ROW_HEIGHT
    );
    assert!(
        composer_suggestion_row_height(true) > composer_suggestion_row_height(false),
        "a phrase row is taller than a command row"
    );
    assert_eq!(
        composer_suggestion_menu_height(1, composer_suggestion_row_height(true), 0.0),
        COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT
            + COMPOSER_SUGGESTION_MENU_VERTICAL_PADDING
            + COMPOSER_SUGGESTION_MENU_PHRASE_ROW_HEIGHT
    );
    assert_eq!(
        composer_suggestion_menu_height(1, composer_suggestion_row_height(true), 30.0),
        COMPOSER_SUGGESTION_MENU_HEADER_HEIGHT
            + COMPOSER_SUGGESTION_MENU_VERTICAL_PADDING
            + COMPOSER_SUGGESTION_MENU_PHRASE_ROW_HEIGHT
            + 30.0
    );
    assert!(
        composer_suggestion_menu_height(
            9,
            composer_suggestion_row_height(true),
            COMPOSER_SUGGESTION_MENU_FOOTER_HEIGHT
        ) <= COMPOSER_SUGGESTION_MENU_MAX_HEIGHT
    );
}

#[gpui::test]
fn runtime_popover_render_keeps_upward_menu_four_pixels_from_trigger(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let placement = composer_runtime_menu_placement(
        Some(Bounds {
            origin: point(px(80.0), px(520.0)),
            size: size(px(112.0), px(32.0)),
        }),
        600.0,
        84.0,
        360.0,
    );
    let trigger_bounds = Rc::new(Cell::new(None));
    let menu_bounds = Rc::new(Cell::new(None));
    let observed_trigger = trigger_bounds.clone();
    let observed_menu = menu_bounds.clone();
    let (_, cx) = cx.add_window_view(|_, _| RuntimePopoverLayoutProbe {
        placement,
        trigger_bounds,
        menu_bounds,
    });

    for _ in 0..3 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }

    let trigger = observed_trigger.get().expect("trigger should be laid out");
    let menu = observed_menu.get().expect("open menu should be laid out");
    let gap = f32::from(trigger.top()) - f32::from(menu.bottom());
    assert!((gap - RUNTIME_MENU_TRIGGER_GAP).abs() <= 1.5, "gap: {gap}");
}

#[gpui::test]
fn runtime_selector_width_tracks_the_selected_label(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let short_width = Rc::new(Cell::new(0.0));
    let long_width = Rc::new(Cell::new(0.0));
    let observed_short_width = short_width.clone();
    let observed_long_width = long_width.clone();
    let (_, cx) = cx.add_window_view(|_, _| RuntimeSelectorWidthProbe {
        short_width,
        long_width,
    });

    for _ in 0..3 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }

    let short_width = observed_short_width.get();
    let long_width = observed_long_width.get();
    assert!(short_width > 0.0, "short selector width: {short_width}");
    assert!(
        long_width > short_width + 100.0,
        "short selector width: {short_width}, long selector width: {long_width}"
    );
}

#[gpui::test]
fn runtime_selector_row_maps_mouse_wheel_to_hidden_horizontal_scroll(cx: &mut TestAppContext) {
    let scroll = gpui::ScrollHandle::new();
    let observed_scroll = scroll.clone();
    let (_, cx) = cx.add_window_view(|_, _| RuntimeSelectorScrollProbe { scroll });

    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.simulate_event(ScrollEvent {
        position: point(px(80.0), px(20.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
        ..Default::default()
    });
    cx.run_until_parked();

    assert!(
        observed_scroll.offset().x < px(0.0),
        "horizontal offset: {:?}",
        observed_scroll.offset().x
    );

    let source = crate::app::app_source();
    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("composer renderer should remain inspectable");
    assert!(composer.contains(".overflow_x_scroll()"));
    assert!(!composer.contains(".overflow_x_scrollbar()"));
}

#[test]
fn scroll_reveal_delta_only_moves_offscreen_children() {
    let viewport = Bounds {
        origin: point(px(100.0), px(40.0)),
        size: size(px(160.0), px(32.0)),
    };
    let visible = Bounds {
        origin: point(px(120.0), px(40.0)),
        size: size(px(32.0), px(32.0)),
    };
    let past_trailing_edge = Bounds {
        origin: point(px(240.0), px(40.0)),
        size: size(px(32.0), px(32.0)),
    };
    let before_leading_edge = Bounds {
        origin: point(px(60.0), px(40.0)),
        size: size(px(32.0), px(32.0)),
    };
    let below_viewport = Bounds {
        origin: point(px(120.0), px(80.0)),
        size: size(px(32.0), px(32.0)),
    };

    assert_eq!(
        scroll_reveal_delta(viewport, visible, RevealAxis::Horizontal),
        None
    );
    assert_eq!(
        scroll_reveal_delta(viewport, past_trailing_edge, RevealAxis::Horizontal),
        Some(px(-12.0))
    );
    assert_eq!(
        scroll_reveal_delta(viewport, before_leading_edge, RevealAxis::Horizontal),
        Some(px(40.0))
    );
    assert_eq!(
        scroll_reveal_delta(viewport, below_viewport, RevealAxis::Vertical),
        Some(px(-40.0))
    );
}

#[gpui::test]
fn runtime_popover_render_keeps_downward_menu_four_pixels_from_trigger(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let placement = composer_runtime_menu_placement(
        Some(Bounds {
            origin: point(px(80.0), px(40.0)),
            size: size(px(112.0), px(32.0)),
        }),
        600.0,
        84.0,
        360.0,
    );
    let trigger_bounds = Rc::new(Cell::new(None));
    let menu_bounds = Rc::new(Cell::new(None));
    let observed_trigger = trigger_bounds.clone();
    let observed_menu = menu_bounds.clone();
    let (_, cx) = cx.add_window_view(|_, _| RuntimePopoverLayoutProbe {
        placement,
        trigger_bounds,
        menu_bounds,
    });

    for _ in 0..3 {
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }

    let trigger = observed_trigger.get().expect("trigger should be laid out");
    let menu = observed_menu.get().expect("open menu should be laid out");
    let gap = f32::from(menu.top()) - f32::from(trigger.bottom());
    assert!((gap - RUNTIME_MENU_TRIGGER_GAP).abs() <= 1.5, "gap: {gap}");
}

#[test]
fn runtime_menu_keeps_agents_without_provider_profiles() {
    let mut agent = AgentSnapshotEntry::from_definition(
        vibex_core::builtin_agent_definitions().first().unwrap(),
        None,
        None,
    );
    agent.added = true;
    agent.enabled = true;
    agent.installed = true;

    let agents =
        ordered_runtime_agent_choices(std::slice::from_ref(&agent), &AgentOrdering::default());
    let catalog = SessionRuntimeOptionCatalog {
        revision: 1,
        agents: Vec::new(),
        auth_sources: Vec::new(),
        options: Vec::new(),
    };

    assert_eq!(agents.len(), 1);
    assert_eq!(agents[0].id, agent.id);
    assert!(runtime_auth_sources_for_agent(&catalog, &agent.id).is_empty());
}

#[test]
fn runtime_agent_row_reuses_the_new_session_agent_ordering() {
    let mut agents = vibex_core::builtin_agent_definitions()
        .iter()
        .filter(|definition| vibex_core::is_user_visible_agent(&definition.id))
        .take(3)
        .map(|definition| {
            let mut agent = AgentSnapshotEntry::from_definition(definition, None, None);
            agent.added = true;
            agent.enabled = true;
            agent.installed = true;
            agent
        })
        .collect::<Vec<_>>();
    assert_eq!(agents.len(), 3);
    let entries = agents
        .iter()
        .map(|agent| AgentOrderEntry {
            id: agent.id.as_str().to_string(),
            label: agent.label.clone(),
        })
        .collect::<Vec<_>>();

    let alphabetical = ordered_runtime_agent_choices(&agents, &AgentOrdering::default());
    assert_eq!(
        alphabetical
            .iter()
            .map(|agent| agent.id.as_str().to_string())
            .collect::<Vec<_>>(),
        ordered_agent_ids(&entries, &AgentOrdering::default())
    );

    // A manual order (drag-adjusted on the new-session selector) wins over
    // the strategy for the Agent row too.
    let manual = AgentOrdering::new(
        AgentSortStrategy::Alphabetical,
        vec![
            agents[2].id.as_str().to_string(),
            agents[0].id.as_str().to_string(),
        ],
    );
    let ordered = ordered_runtime_agent_choices(&agents, &manual);
    assert_eq!(ordered[0].id, agents[2].id);
    assert_eq!(ordered[1].id, agents[0].id);
    assert_eq!(ordered[2].id, agents[1].id);

    // Disabled Agents leave the row even when the manual order mentions them.
    agents[2].enabled = false;
    let ordered = ordered_runtime_agent_choices(&agents, &manual);
    assert_eq!(ordered.len(), 2);
    assert!(ordered.iter().all(|agent| agent.id != agents[2].id));
    assert_eq!(ordered[0].id, agents[0].id);
}

#[test]
fn runtime_menu_keeps_provider_profiles_without_models() {
    let mut agent = AgentSnapshotEntry::from_definition(
        vibex_core::builtin_agent_definitions().first().unwrap(),
        None,
        None,
    );
    agent.added = true;
    agent.enabled = true;
    agent.installed = true;
    let profile = runtime_profile_summary(agent.id.clone(), Vec::new());

    let catalog = build_runtime_option_catalog_for_agents(
        std::slice::from_ref(&agent),
        std::slice::from_ref(&profile),
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    let auth_sources = runtime_auth_sources_for_agent(&catalog, &agent.id);

    assert_eq!(auth_sources.len(), 1);
    assert_eq!(
        runtime_auth_source_model_count(&catalog, &agent.id, &auth_sources[0].source),
        0
    );
    let groups = runtime_provider_groups_for_query(
        &catalog,
        std::slice::from_ref(&agent.id),
        "",
        false,
        &[],
        None,
        &[],
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    assert!(
        groups.is_empty(),
        "a provider profile with no models contributes no group"
    );
    assert!(
        runtime_model_choices(&catalog, &agent.id, &auth_sources[0].source, None, &[]).is_empty()
    );
}

/// The provider/model filter belongs to the popover that shows it.
///
/// A query left behind reopens the panel on a narrowed list whose term the
/// user can no longer see or edit, so the reset runs when the popover folds
/// away and again when it comes back: the paths that replace the popover (a
/// sibling chip's menu, Configure Agent, the attachment preview) tear it
/// down without the exit timeline.
#[test]
fn runtime_provider_search_does_not_outlive_the_popover() {
    let source = crate::app::app_source();
    let reset = source
        .split_once("    fn clear_runtime_provider_search(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Whether the Agent row is locked"))
        .map(|(body, _)| body)
        .expect("the provider search reset should remain inspectable");
    assert!(
        reset.contains("composer_runtime_search") && reset.contains("new_session_runtime_search"),
        "the composer and the new-session home share one popover shape, so both fields reset"
    );
    assert!(
        reset.contains("set_value(\"\", window, cx)"),
        "the reset must empty the field instead of leaving its text in place"
    );

    let closing = source
        .split_once("    fn finish_runtime_menu_close(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("the popover teardown should remain inspectable");
    assert!(
        closing.contains("self.clear_runtime_provider_search(window, cx);"),
        "folding the popover away must clear the search"
    );

    let composer_opening = source
        .split_once("    fn set_composer_runtime_menu_open(")
        .and_then(|(_, tail)| tail.split_once("\n    fn navigate_composer_runtime_menu("))
        .map(|(body, _)| body)
        .expect("composer menu opening should remain inspectable");
    let new_session_opening = source
        .split_once("    fn set_new_session_runtime_menu_open(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_runtime_choice_menu_open("))
        .map(|(body, _)| body)
        .expect("new-session menu opening should remain inspectable");
    for (surface, opening) in [
        ("composer", composer_opening),
        ("new-session", new_session_opening),
    ] {
        assert!(
            opening.contains("self.clear_runtime_provider_search(window, cx);"),
            "reopening the {surface} popover must start from an empty search"
        );
    }
}

/// A menu that is not up has no exit to play.
///
/// `runtime_menu_closing_since` is what holds the closing panel in the tree
/// — both cascades open on `menu_open || closing.is_some()` — and
/// `menu_out` starts at full opacity, so a timeline started for a menu that
/// was never opened mounts the panel *inside* its own exit: picking a run
/// option from a sibling dropdown (mode, thinking depth) called
/// `choose_runtime_selection` with the Agent/provider menu closed and
/// flashed the whole panel beside its trigger.
#[test]
fn the_runtime_menu_exit_timeline_only_plays_for_a_mounted_panel() {
    let source = crate::app::app_source();
    let begin = source
        .split_once("    fn begin_runtime_menu_close(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Unmount the popover once the exit timeline has elapsed.")
        })
        .map(|(body, _)| body)
        .expect("the runtime menu exit should remain inspectable");
    let guard = begin
        .find("if !self.new_session_runtime_menu_open && !self.composer_runtime_menu_open {")
        .expect("the exit must refuse to start while neither menu is up");
    let timeline = begin
        .find("self.runtime_menu_closing_since = Some(Instant::now());")
        .expect("a mounted panel must still play the exit timeline");
    assert!(
        guard < timeline,
        "the panel has to be up before the exit timeline starts"
    );

    // Both surface entry points still close the menu they were opened from.
    for (name, opener, closer) in [
        (
            "composer",
            "    fn choose_runtime_selection(",
            "\n    fn initialize_uninitialized_session_runtime(",
        ),
        (
            "new-session",
            "    fn choose_new_session_runtime(",
            "\n    fn set_runtime_feature_value(",
        ),
    ] {
        let choose = source
            .split_once(opener)
            .and_then(|(_, tail)| tail.split_once(closer))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("the {name} chooser should remain inspectable"));
        assert!(
            choose.contains("self.begin_runtime_menu_close(window, cx);")
                || choose.contains("this.begin_runtime_menu_close(window, cx);"),
            "choosing from the {name} cascade must still fade its own panel out"
        );
    }
}

#[test]
fn runtime_menus_integrate_default_account_authentication_and_return_to_models() {
    let source = crate::app::app_source();
    let menu_view = source
        .split_once("enum ComposerRuntimeMenuView {")
        .and_then(|(_, tail)| tail.split_once("\n}"))
        .map(|(body, _)| body)
        .expect("runtime menu view should remain inspectable");
    let menu_opening = source
        .split_once("    fn set_composer_runtime_menu_open(")
        .and_then(|(_, tail)| tail.split_once("\n    fn navigate_composer_runtime_menu("))
        .map(|(body, _)| body)
        .expect("runtime menu opening should remain inspectable");
    let operations = source
        .split_once("    fn load_runtime_authentication_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn retry_runtime_selection("))
        .map(|(body, _)| body)
        .expect("runtime authentication operations should remain inspectable");
    let renderer = source
        .split_once("    fn render_runtime_authentication_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_runtime_cascade("))
        .map(|(body, _)| body)
        .expect("runtime authentication renderer should remain inspectable");
    let grouped_models = source
        .split_once("    fn render_provider_model_groups(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_runtime_cascade("))
        .map(|(body, _)| body)
        .expect("grouped provider/model renderer should remain inspectable");
    let agent_row = source
        .split_once("    fn render_runtime_agent_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_provider_model_groups("))
        .map(|(body, _)| body)
        .expect("provider/model Agent row should remain inspectable");
    let agent_switch = source
        .split_once("    fn choose_runtime_menu_agent(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_new_session_runtime_menu_open("))
        .map(|(body, _)| body)
        .expect("Agent row activation should remain inspectable");
    let new_session = source
        .split_once("    fn render_new_session_runtime_cascade(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_panel("))
        .map(|(body, _)| body)
        .expect("new-session runtime cascade should remain inspectable");
    let current_session = source
        .split_once("    fn render_composer_runtime_cascade(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_runtime_options("))
        .map(|(body, _)| body)
        .expect("current-session runtime cascade should remain inspectable");
    let provider_groups = source
        .split_once("fn runtime_provider_groups_for_query(")
        .and_then(|(_, tail)| {
            tail.split_once("\n/// Flatten the groups into the order the keyboard cursor walks.")
        })
        .map(|(body, _)| body)
        .expect("provider group projection should remain inspectable");
    let agent_chip = source
        .split_once("    fn render_runtime_agent_chip(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Agent logo row at the top of the provider/model layer.")
        })
        .map(|(body, _)| body)
        .expect("provider/model Agent chip should remain inspectable");

    assert!(menu_view.contains("Authentication"));
    assert!(
        menu_opening
            .contains("self.composer_runtime_menu_view = ComposerRuntimeMenuView::AuthSource;"),
        "opening the current-session selector must restore the selected provider/model layer"
    );
    assert!(
        !menu_opening.contains("self.composer_runtime_menu_view = ComposerRuntimeMenuView::Agent;"),
        "opening the current-session selector must not reset to Agent selection"
    );
    assert!(provider_groups.contains("RuntimeAuthSourceKind::AgentAccount"));
    assert!(provider_groups.contains("sort_by_key"));
    assert!(
        provider_groups.contains("matches!(left.kind, RuntimeAuthSourceKind::AgentAccount)"),
        "an unused source list still puts Agent accounts before Providers"
    );
    assert!(provider_groups.contains("runtime_auth_source_use_count"));
    assert!(provider_groups.contains("runtime_selection_use_count"));
    assert!(provider_groups.contains("RuntimeAuthSourceAvailability::Verifying"));
    assert!(provider_groups.contains("RuntimeAuthSourceAvailability::DiscoveringModels"));
    assert!(
        provider_groups.contains("ranked.sort_by_key"),
        "search must rank matches before the frequency ordering"
    );
    assert!(grouped_models.contains("ComposerRuntimeMenuView::Authentication"));
    assert!(grouped_models.contains("load_runtime_authentication_menu("));
    assert!(grouped_models.contains("Input::new(&search)"));
    assert!(
        !grouped_models.contains("capture_key_down"),
        "`Input` resolves up/down/enter as bindings before key listeners run, so the              provider/model list must navigate through captured actions"
    );
    assert!(grouped_models.contains("_: &InputMoveUp"));
    assert!(grouped_models.contains("_: &InputMoveDown"));
    assert!(grouped_models.contains("_: &InputEnter"));
    assert!(grouped_models.contains("_: &InputEscape"));
    assert!(grouped_models.contains("RuntimeProviderNav::Previous"));
    assert!(grouped_models.contains("RuntimeProviderNav::Next"));
    assert!(grouped_models.contains("RuntimeProviderNav::Apply"));
    assert!(grouped_models.contains("RuntimeProviderNav::Dismiss"));
    assert!(
        grouped_models.contains("runtime_provider_search_focus_pending"),
        "the popover focuses its own panel on open, so the search field has to claim              focus before typing or arrow keys can reach it"
    );
    assert!(
        grouped_models.contains("window.defer(cx, move |window, cx| {"),
        "claiming search focus from on_prepaint must be deferred until after the frame so a11y set_focus is never called twice in one frame"
    );
    assert!(
        menu_opening.contains("self.runtime_provider_search_focus_pending = true;"),
        "opening the current-session selector must hand focus to the search field"
    );
    assert!(provider_groups.contains("runtime_model_choices("));
    assert!(
        grouped_models.contains("self.render_runtime_agent_row("),
        "the provider/model layer must own the one-step Agent row"
    );
    assert!(
        !grouped_models.contains("composer-runtime-provider-back-agent"),
        "the provider/model layer must not send the user back to a separate Agent step"
    );
    assert!(
        !grouped_models.contains("ComposerRuntimeMenuView::Agent"),
        "the provider/model layer must not navigate to a separate Agent layer"
    );
    assert!(
        agent_row.contains("self.runtime_agent_choices()"),
        "the Agent row must use the ordering shared with the new-session selector"
    );
    assert!(
        source.contains(
            "ordered_runtime_agent_choices(&self.agent_snapshots, &self.agent_ordering())"
        ),
        "the Agent row and the new-session selector must share one ordering projection"
    );
    assert!(agent_row.contains(".track_scroll(&self.runtime_agent_row_scroll)"));
    assert!(
        agent_row.contains(".overflow_x_scroll()"),
        "the Agent row must keep one x-only scroll driver so a vertical wheel            still moves it horizontally"
    );
    assert!(!agent_row.contains(".overflow_x_scrollbar()"));
    assert!(agent_row.contains("scroll_chip_into_view(&reveal_scroll, bounds, window)"));
    assert!(
        agent_row.contains("runtime_agent_row_reveal_pending"),
        "the selected Agent must be revealed inside the scrollable row"
    );
    assert!(agent_row.contains("runtime_agent_icon(&identity)"));
    assert!(
        agent_chip.contains(".aria_label(aria_label)"),
        "the Agent chips are divs now, so the accessible name is set explicitly"
    );
    assert!(agent_chip.contains(".tooltip("));
    assert!(agent_chip.contains("this.choose_runtime_menu_agent("));
    assert!(
        agent_chip.contains(".bg(cx.theme().primary)"),
        "the viewed chip wears a 2px accent bar on the row's bottom hairline"
    );
    assert!(
        agent_chip.contains("hover_blend(") && agent_chip.contains("hover_listener("),
        "chip hover must fade rather than snap"
    );
    assert!(
        agent_switch.contains("self.apply_new_session_agent(agent_id, cx)"),
        "the new-session Agent row must reuse the home-chip Agent switch"
    );
    assert!(
        agent_switch.contains("ComposerRuntimeMenuView::AuthSource"),
        "an Agent switch must stay on the provider/model layer"
    );
    assert!(
        !agent_switch.contains("new_session_runtime_menu_open = false"),
        "switching Agent from the row must not dismiss the provider/model menu"
    );
    assert!(
        agent_switch.contains("self.runtime_agent_row_reveal_pending = true;")
            && agent_switch.contains("self.runtime_provider_scroll_to_selection = true;"),
        "an Agent switch must re-arm both reveals for the newly scoped list"
    );
    assert!(grouped_models.contains(".text_color(cx.theme().foreground.opacity(0.84))"));
    assert!(grouped_models.contains(".track_scroll(&provider_scroll)"));
    assert!(
        grouped_models.contains(".overflow_y_scroll()"),
        "the grouped provider/model list must keep `provider_scroll` as the \
         real scroll driver so keyboard reveal can move it"
    );
    assert!(
        grouped_models.contains(".pinned_scrollbar(&provider_scroll, ScrollbarAxis::Vertical)"),
        "the bar must be pinned outside the scrolling node; attached to it, \
         GPUI drags the bar up with the rows"
    );
    assert!(grouped_models.contains("scroll_row_into_view(&reveal_scroll, bounds, window)"));
    // Route rows are the selectable rows of their group, so they need the
    // same pointer feedback as a model row. The accordion item they sit in
    // is disabled to stop it folding, and a disabled item's `.hover(...)`
    // is never installed, so the wash has to be painted by the row itself.
    assert!(
        grouped_models.contains("hover_blend(&row_id, rest_background, highlight_background)"),
        "a route row must blend its own hover wash; the disabled accordion \
         item around it does not receive one"
    );
    assert!(
        !grouped_models.contains(".hover(move |style| style.bg(hover)"),
        "a disabled accordion item never installs `.hover(...)`, so the wash \
         must not be asked of it"
    );
    assert!(menu_opening.contains("runtime_provider_scroll_to_selection = true;"));
    assert!(menu_opening.contains("runtime_agent_row_reveal_pending = true;"));
    assert!(
        !current_session.contains("ComposerRuntimeMenuView::Agent"),
        "the current-session cascade must not keep a separate Agent layer"
    );
    for cascade in [new_session, current_session] {
        assert!(cascade.contains("render_provider_model_groups("));
        assert!(cascade.contains("ComposerRuntimeMenuView::Authentication"));
    }
    assert!(operations.contains("list_agent_auth_contexts()"));
    assert!(operations.contains("list_agent_auth_methods("));
    assert!(operations.contains("authenticate_agent_context("));
    assert!(operations.contains("verify_agent_auth_context("));
    assert_eq!(
        operations
            .matches("ComposerRuntimeMenuView::AuthSource")
            .count(),
        4,
        "authentication and verification must return both menus to the grouped model layer"
    );
    assert!(
        operations
            .matches("load_agent_runtime_catalog(cx);")
            .count()
            >= 2
    );
    assert!(renderer.contains("No interactive sign-in method reported"));
    assert!(renderer.contains("Manage login"));
    assert!(renderer.contains("Verify"));
    assert!(!renderer.contains("AgentAuthMethodKind::Environment =>"));
}

#[test]
fn provider_changes_install_configured_catalog_before_capability_enrichment() {
    let source = crate::app::app_source();
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_runtime_catalog("))
        .map(|(body, _)| body)
        .expect("agent overview should remain inspectable");
    let profile_fetch = overview
        .find("backend.management().list_profiles().await")
        .expect("provider summaries should be fetched with the overview");
    let configured_catalog_assignment = overview
        .find("this.runtime_catalog =")
        .expect("configured catalog should be installed immediately");
    let configured_catalog_builder = overview
        .find("build_runtime_option_catalog_for_agents(")
        .expect("Agent-level catalog builder should be used");
    let enriched_catalog = overview
        .find("this.load_agent_runtime_catalog(cx);")
        .expect("capability enrichment should follow the configured catalog");

    assert!(profile_fetch < configured_catalog_assignment);
    assert!(configured_catalog_assignment < configured_catalog_builder);
    assert!(configured_catalog_builder < enriched_catalog);
    assert!(
        overview
            .matches("this.load_agent_runtime_catalog(cx);")
            .count()
            >= 1
    );
    assert!(overview.contains("this.runtime_catalog.is_none()"));
    assert!(overview.contains("self.agent_catalog_generation = self.agent_catalog_generation"));
    assert!(overview.contains("catalog_generation"));
}

#[test]
fn provider_config_events_split_static_and_enriched_catalog_reload() {
    let source = crate::app::app_source();
    let configured_catalog = source
        .split_once("    fn load_agent_configured_catalog(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_overview("))
        .map(|(body, _)| body)
        .expect("configured catalog loader should remain inspectable");
    let handler = source
        .split_once("    fn apply_desktop_event(")
        .and_then(|(_, tail)| tail.split_once("\n    fn rebuild_timeline_sizes("))
        .map(|(body, _)| body)
        .expect("desktop event handler should remain inspectable");

    assert!(configured_catalog.contains(".list_agents(AgentListRequest"));
    assert!(configured_catalog.contains(".list_profiles().await?"));
    assert!(configured_catalog.contains("build_runtime_option_catalog_for_agents("));
    assert!(configured_catalog.contains("this.runtime_catalog.is_none()"));
    assert!(configured_catalog.contains("this.load_agent_runtime_catalog(cx);"));
    assert!(
        configured_catalog
            .matches("this.load_agent_runtime_catalog(cx);")
            .count()
            >= 3,
        "both configured-catalog failure branches must still enrich"
    );
    assert!(!configured_catalog.contains("list_sessions("));
    assert!(!configured_catalog.contains("list_workspaces("));
    assert!(handler.contains("DesktopEvent::ProviderConfigChanged(event)"));
    assert!(handler.contains("ProviderConfigChangePhase::ProfilesChanged"));
    assert!(handler.contains("self.load_agent_configured_catalog(cx)"));
    assert!(handler.contains("ProviderConfigChangePhase::RuntimeOptionsChanged"));
    assert!(handler.contains("self.load_agent_runtime_catalog(cx)"));
}

/// A failed overview already invalidated any catalogue read that started
/// before it, so it has to start its own. Without that, a failed
/// session/workspace read left the provisional catalogue — every Agent
/// showing no thinking depth, mode or feature — in place. The success path
/// keeps the generation guard: a newer configured catalogue installs the
/// newer provider snapshot and loads the same catalogue on its own.
#[test]
fn a_failed_overview_still_loads_the_catalogue() {
    let source = crate::app::app_source();
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_runtime_catalog("))
        .map(|(body, _)| body)
        .expect("agent overview should remain inspectable");
    let success_guard = overview
        .find(
            "if this.agent_catalog_generation == catalog_generation\n                                && include_agent_catalog",
        )
        .expect("the success path should keep the newer-provider guard");
    let failure = overview
        .find("this.agent_error = Some(format!(\"{}: {}\", error.code, error.message));")
        .expect("the overview failure branch should remain inspectable");
    assert!(
        success_guard < failure,
        "the guard belongs to the success path, not the failure paths"
    );
    assert_eq!(
        overview
            .matches("this.load_agent_runtime_catalog(cx);")
            .count(),
        3,
        "the success path and both failure branches must enrich"
    );
}

/// A failed authoritative read is retried once, and a fresh request clears
/// that retry so the failure cannot leave the provisional catalogue in place
/// for the rest of the process.
#[test]
fn a_failed_catalogue_read_is_retried_once() {
    let source = crate::app::app_source();
    let wrapper = source
        .split_once("    fn load_agent_runtime_catalog(")
        .and_then(|(_, tail)| tail.split_once("\n    fn load_agent_runtime_catalog_inner("))
        .map(|(body, _)| body)
        .expect("the catalogue entry point should remain inspectable");
    let inner = source
        .split_once("    fn load_agent_runtime_catalog_inner(")
        .and_then(|(_, tail)| tail.split_once("\n    fn schedule_agent_catalog_retry("))
        .map(|(body, _)| body)
        .expect("the catalogue read should remain inspectable");
    let retry = source
        .split_once("    fn schedule_agent_catalog_retry(")
        .and_then(|(_, tail)| tail.split_once("\n    fn reconcile_new_session_runtime_selection("))
        .map(|(body, _)| body)
        .expect("the catalogue retry should remain inspectable");

    assert!(wrapper.contains("self.agent_catalog_retry_pending = false;"));
    assert!(wrapper.contains("self.load_agent_runtime_catalog_inner(cx);"));
    assert!(inner.contains("this.schedule_agent_catalog_retry(retry_entity, cx);"));
    assert!(inner.contains("this.agent_catalog_retry_pending = false;"));
    assert!(retry.contains("AGENT_CATALOG_RETRY_BACKOFF"));
    assert!(retry.contains("this.load_agent_runtime_catalog_inner(cx);"));
    assert!(!retry.contains("load_agent_runtime_catalog(cx);"));
}

#[test]
fn new_session_uses_one_provider_model_cascade() {
    let source = crate::app::app_source();
    let panel = source
        .split_once("    fn render_new_session_panel(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_turn_preview_rail("))
        .map(|(body, _)| body)
        .expect("new-session panel should remain inspectable");

    assert_eq!(
        panel.matches("render_new_session_runtime_cascade(").count(),
        1
    );
    assert_eq!(
        panel.matches("render_new_session_runtime_choice(").count(),
        2
    );
    assert!(!panel.contains("strings.model_provider_label"));
    assert!(!panel.contains("strings.model_label"));
}

/// A session group renders one composer per pane, so the derived pieces of
/// the runtime cascade must be shared and mounted lazily. Both were once
/// paid per pane, per frame.
#[test]
fn split_composers_share_the_runtime_cascade_and_mount_closed_menus_lazily() {
    let source = crate::app::app_source();
    let memo = source
        .split_once("    fn runtime_cascade_projection_for(")
        .and_then(|(_, tail)| tail.split_once("\n    fn selected_runtime_selection("))
        .map(|(body, _)| body)
        .expect("the cascade memo should remain inspectable");
    // One entry per distinct selection, not a single slot two panes thrash.
    assert!(memo.contains("RUNTIME_CASCADE_PROJECTION_MEMO_LIMIT"));
    assert!(memo.contains(".position("));
    assert!(!memo.contains("Option<("));

    let popover = source
        .split_once("    fn render_runtime_choice_popover(")
        .and_then(|(_, tail)| tail.split_once("\n    #[allow(clippy::too_many_arguments)]"))
        .map(|(body, _)| body)
        .expect("the runtime choice popover should remain inspectable");
    // A closed menu builds no rows; the row count still sizes the menu.
    assert!(popover.contains("let rows = if menu_open { items() } else { Vec::new() }"));
    assert!(popover.contains("composer_runtime_choice_menu_height(choice_count, max_height)"));
    assert!(popover.contains("items: impl FnOnce() -> Vec<RuntimeChoiceMenuItem>"));
}

/// A chip pressed in one pane must not open the same chip in the others.
///
/// Every pane builds the same Composer, so the menu flags are shared and a
/// popover keys its open state by element id. Both have to name the pane:
/// the flag alone left every cascade open, and a shared id made the panes
/// one popover repeated — each anchored to whichever pane painted a trigger
/// last, which put one pane's menu over another pane's Composer.
#[test]
fn split_composer_menus_belong_to_the_pane_that_opened_them() {
    let source = crate::app::app_source();

    let cascade = source
        .split_once("    fn render_composer_runtime_cascade(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_runtime_options("))
        .map(|(body, _)| body)
        .expect("the composer cascade should remain inspectable");
    assert!(cascade.contains("let focused_pane = self.composer_menu_scope_focused();"));
    assert!(cascade.contains("let menu_open = self.composer_runtime_menu_open && focused_pane;"));
    assert!(cascade.contains(".filter(|_| focused_pane);"));
    assert!(cascade.contains("Popover::new(format!(\"composer-runtime-cascade{scope}\"))"));

    // The docked options column shares the cascade's pane scope: its rows
    // and its scroll id carry the same suffix, so one pane's column cannot
    // open or scroll inside another pane's panel.
    let options = source
        .split_once("    fn render_composer_runtime_options(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer_terminal_menu("))
        .map(|(body, _)| body)
        .expect("the docked options column should remain inspectable");
    assert!(options.contains("let scope = self.composer_menu_scope();"));
    assert!(options.contains("composer-runtime-options{scope}"));

    let popover = source
        .split_once("    fn render_runtime_choice_popover(")
        .and_then(|(_, tail)| tail.split_once("\n    #[allow(clippy::too_many_arguments)]"))
        .map(|(body, _)| body)
        .expect("the runtime choice popover should remain inspectable");
    assert!(popover.contains(
        "scope_focused && self.runtime_choice_menu_open.as_deref() == Some(menu_id.as_str())"
    ));
}

/// A split's panes must not all report the last pane's Composer bounds.
///
/// The Composer geometry is what the command menu and the runtime cascade
/// anchor to. Held on the workbench, every pane's prepaint overwrote it and
/// the surface that read it opened over whichever pane was painted last;
/// held on the view, each pane keeps its own. Prepaint runs after the whole
/// tree is built, so the measurement is parked by session id and adopted by
/// the view the next time that pane renders.
#[test]
fn composer_geometry_belongs_to_the_pane_that_measured_it() {
    let source = crate::app::app_source();

    let view = source
        .split_once("pub struct SessionView {")
        .and_then(|(_, tail)| tail.split_once("\nimpl SessionView {"))
        .map(|(body, _)| body)
        .expect("the session view should remain inspectable");
    assert_eq!(
        view.matches("composer_geometry: ComposerGeometry,").count(),
        1
    );

    let composer = source
        .split_once("    fn render_composer(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_runtime_failure("))
        .map(|(body, _)| body)
        .expect("the composer renderer should remain inspectable");
    let adopt = composer
        .find("self.adopt_composer_geometry();")
        .expect("a pane's composer must adopt its own bounds");
    let read = composer
        .find("self.view_runtime_selection()")
        .expect("the composer reads the borrowed view's runtime");
    assert!(
        adopt < read,
        "the bounds have to be in place before they are read"
    );
    // Both measurements a pane takes — the surface and the input slot — are
    // parked under that pane's session, never written into the borrow.
    assert!(composer.contains("surface_session.as_deref(),"));
    assert!(composer.contains("input_session.as_deref(),"));
    assert_eq!(composer.matches(".record_composer_geometry(").count(), 2);
    assert!(!composer.contains("this.composer_geometry.surface_bounds ="));
}

/// A divider drag must not leave a selection behind.
///
/// The divider is a drag source, so the pointer leaves its grab band with
/// the button down and the window-level selection layer anchors a selection
/// at the seam — while the drag is live it ignores the pointer, so the
/// selection extends on the moves that follow the release. The divider's own
/// hitbox occludes, so no ancestor of it is in the press's bubble path; the
/// guard band painted in front of it is, and suppresses the selection.
#[test]
fn a_split_divider_press_suppresses_text_selection() {
    let source = crate::app::app_source();

    let node = source
        .split_once("    fn render_session_group_node(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_pane("))
        .map(|(body, _)| body)
        .expect("the group layout renderer should remain inspectable");
    assert!(node.contains("for index in 0..children_len - 1 {"));
    assert!(node.contains("guards.push(session_group_split_guard("));
    // The guards ride the group's own box, so they are painted over the
    // dividers instead of under them.
    assert!(node.contains(".child(split)\n                    .children(guards)"));

    let guard = source
        .split_once("fn session_group_split_guard(")
        .and_then(|(_, tail)| tail.split_once("\n/// The half-pane hint"))
        .map(|(body, _)| body)
        .expect("the split guard should remain inspectable");
    assert!(guard.contains(".on_mouse_down(MouseButton::Left"));
    assert!(guard.contains("gpui_base::GlobalState::suppress_text_selection(cx);"));
    // It has to be hovered for the press to reach it, and it must not
    // occlude, or the divider underneath would stop owning the drag.
    assert!(!guard.contains(".occlude()"));
}

/// A group tab is the sidebar row in a narrower lane.
///
/// The same running sweep on the title, and the row's own status gate on the
/// right — one projection and one gate function, so the two surfaces cannot
/// drift into disagreeing about a session.
#[test]
fn session_group_tabs_carry_the_sidebar_running_cue_and_status_mark() {
    let source = crate::app::app_source();

    let pane = source
        .split_once("    fn render_session_group_pane(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_session_group_pane_content("))
        .map(|(body, _)| body)
        .expect("the group pane renderer should remain inspectable");
    assert!(pane.contains("ShimmerText::new(title.clone())"));
    assert!(pane.contains("TIMELINE_SHIMMER_SWEEP"));
    assert!(pane.contains("TIMELINE_SHIMMER_SPREAD"));
    // The tab asks the row's gate rather than reaching for the mark builder,
    // which answers every state: asking it directly is what made a settled
    // tab wear the idle dot its row withholds.
    assert!(pane.contains("sidebar_session_state_mark("));
    assert!(
        !pane.contains("session_status_mark_for("),
        "the tab must take the row's gate, not the unconditional mark builder"
    );
    // The tab resolves the row's state through the one projection, so the
    // optimistic dispatch and the parked requests reach it too.
    assert!(pane.contains("self.sidebar_session_row_state(session)"));
    assert!(!pane.contains("sidebar_session_status_color("));

    let projection = source
        .split_once("    fn sidebar_session_row_state(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The hour a row reports for a queued send"))
        .map(|(body, _)| body)
        .expect("the shared row projection should remain inspectable");
    assert!(projection.contains(".pending_user_request_ids"));
    // The row starts from the shared projection, which folds a terminal
    // session's observation in, so a working or waiting Agent inside a PTY
    // reaches the row instead of stopping at "the session row is open".
    assert!(
        projection.contains("let state = session.display_state();"),
        "the row must resolve a terminal session's activity, not its lifecycle state"
    );
    assert!(projection.contains("sidebar_session_display_state(state,"));

    // Both lanes resolve their mark through the same gate.
    let gate = source
        .split_once("fn sidebar_session_state_mark(")
        .and_then(|(_, tail)| tail.split_once("\n/// Projects the state a sidebar row shows."))
        .map(|(body, _)| body)
        .expect("the shared state gate should remain inspectable");
    assert!(gate.contains("display_state == AgentSessionState::NeedsInput"));
    assert!(
        gate.contains("display_state == AgentSessionState::Idle"),
        "a settled session earns no mark on either surface"
    );
    assert!(gate.contains("session_status_mark_for("));
    let column = source
        .split_once("    fn render_sidebar_status_column(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_sidebar_session("))
        .map(|(body, _)| body)
        .expect("the status column should remain inspectable");
    assert!(
        column.contains("sidebar_session_state_mark("),
        "the row must keep resolving through the same gate"
    );

    let mark = source
        .split_once("fn session_status_mark_for(")
        .and_then(|(_, tail)| {
            tail.split_once("\n/// Whether a session's state earns a mark at all")
        })
        .map(|(body, _)| body)
        .expect("the shared status mark should remain inspectable");
    assert!(mark.contains("ActivityIndicator::sidebar(id)"));
    // The gate is the mark builder's only caller, so neither lane can reach
    // past it to draw a state the row deliberately withholds.
    assert!(gate.contains("session_status_mark_for("));
    assert!(pane.contains("session-group-tab-title-{session_id}"));
}

#[test]
fn inline_composer_attachment_offsets_use_utf16_units() {
    let attachment = inline_composer_attachment(1, "unicode");
    let raw_text = format!("\u{1f642}\u{4e2d}{}tail", attachment.marker);

    let (text, attachments) = composer_submission_payload(&raw_text, &[attachment]);

    assert_eq!(text, "\u{1f642}\u{4e2d} tail");
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].inline_text_offset, Some(3));
}

#[test]
fn copying_inline_composer_images_keeps_vibex_attachment_metadata() {
    let attachment = inline_composer_attachment(1, "diagram");
    let raw_text = format!(
        "before{}after",
        inline_composer_attachment_insertion(&attachment.marker)
    );
    let clipboard = inline_composer_clipboard_item(
        &raw_text,
        std::slice::from_ref(&attachment),
        0..raw_text.len(),
    )
    .expect("a selection containing an image should use the Vibex clipboard format");

    assert_eq!(clipboard.text().as_deref(), Some("before image after"));
    let ClipboardEntry::String(string) = &clipboard.entries()[0] else {
        panic!("inline image copy should expose a string entry");
    };
    let metadata = string
        .metadata_json::<VibexMessageClipboard>()
        .expect("inline image copy should include Vibex metadata");
    assert_eq!(metadata.text, "before after");
    assert_eq!(metadata.attachments.len(), 1);
    assert_eq!(metadata.attachments[0].label, "diagram");

    let (insertion, inline_attachments, _) =
        vibex_message_composer_insertion(&metadata.text, &metadata.attachments, 1)
            .expect("copied image metadata should paste back into the composer");
    assert_eq!(
        composer_submission_payload(&insertion, &inline_attachments).0,
        metadata.text
    );
}

#[test]
fn inline_composer_attachment_metadata_survives_marker_undo_until_draft_save() {
    let attachment = inline_composer_attachment(1, "diagram");
    let text_with_marker = format!("before{}after", attachment.marker);

    assert!(
        inline_composer_clipboard_item(
            &text_with_marker,
            std::slice::from_ref(&attachment),
            0..text_with_marker.len(),
        )
        .is_some()
    );
    let source = crate::app::app_source();
    let sync = source
        .split_once("    fn sync_inline_composer_attachments(")
        .and_then(|(_, tail)| tail.split_once("\n    fn add_composer_path("))
        .map(|(body, _)| body)
        .expect("composer attachment sync should remain inspectable");
    assert!(sync.contains("undo/redo"));
    assert!(!sync.contains(".retain("));
}

#[test]
fn copied_user_message_keeps_images_for_vibex_and_uses_plain_placeholders_elsewhere() {
    let text = "\u{1f642}\u{4e2d} tail";
    let image = MessageAttachment {
        label: "diagram.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some("file:///tmp/diagram.png".into()),
        inline_text_offset: Some(3),
    };

    let clipboard = user_message_clipboard_item(text, std::slice::from_ref(&image));

    assert_eq!(
        clipboard.text().as_deref(),
        Some("\u{1f642}\u{4e2d} image tail")
    );
    let ClipboardEntry::String(string) = &clipboard.entries()[0] else {
        panic!("message clipboard should expose a string entry");
    };
    let metadata = string
        .metadata_json::<VibexMessageClipboard>()
        .expect("Vibex metadata should remain available to the composer");
    assert!(metadata.is_supported());
    assert_eq!(metadata.text, text);
    assert_eq!(metadata.attachments, vec![image.clone()]);

    let (insertion, inline_attachments, serial) =
        vibex_message_composer_insertion(&metadata.text, &metadata.attachments, 7)
            .expect("local image metadata should become a composer attachment");
    let (round_trip_text, round_trip_attachments) =
        composer_submission_payload(&insertion, &inline_attachments);
    assert_eq!(serial, 8);
    assert_eq!(round_trip_text, text);
    assert_eq!(round_trip_attachments, vec![image]);
}

#[test]
fn copied_text_only_message_uses_the_regular_clipboard_shape() {
    let clipboard = user_message_clipboard_item("plain text", &[]);

    assert_eq!(clipboard.text().as_deref(), Some("plain text"));
    let ClipboardEntry::String(string) = &clipboard.entries()[0] else {
        panic!("text clipboard should expose a string entry");
    };
    assert!(string.metadata.is_none());
}

#[test]
fn inline_composer_attachment_marker_reserves_the_full_token_label() {
    let marker = inline_composer_attachment_marker(7);
    let insertion = inline_composer_attachment_insertion(&marker);

    assert!(marker.starts_with("attachment_7"));
    assert!(marker.contains(COMPOSER_INLINE_ATTACHMENT_MARKER_RESERVE));
    assert!(marker.ends_with(COMPOSER_INLINE_ATTACHMENT_SUFFIX));
    assert!(
        marker
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '.'))
    );
    assert_eq!(insertion, format!(" {marker} "));
    assert_eq!(
        inline_composer_attachment_padded_range(&insertion, 1..1 + marker.len()),
        0..insertion.len()
    );
    assert!(COMPOSER_INLINE_ATTACHMENT_MARKER_RESERVE.len() >= 8);
}

#[test]
fn inline_composer_attachment_overlay_requires_visible_row_and_input_bounds() {
    let input_bounds = Bounds {
        origin: point(px(20.0), px(40.0)),
        size: Size {
            width: px(400.0),
            height: px(80.0),
        },
    };
    let visible = Bounds {
        origin: point(px(32.0), px(56.0)),
        size: Size {
            width: px(160.0),
            height: px(20.0),
        },
    };
    let above = Bounds {
        origin: point(px(32.0), px(20.0)),
        size: visible.size,
    };

    assert_eq!(
        composer_buffer_row_for_offset("first\nsecond\nthird", 13),
        2
    );
    assert!(composer_attachment_bounds_are_visible(
        visible,
        input_bounds
    ));
    assert!(!composer_attachment_bounds_are_visible(above, input_bounds));
}

/// A marker whose row is only partly on screen still paints its text, so it
/// must still paint its chip.
///
/// The overlay draws over the marker, and the marker is plain text the
/// textarea paints for any row that is even partly inside the viewport. A
/// row clipped by the top or bottom edge therefore used to keep the text and
/// lose the chip, which is the raw `attachment_…_vbx` marker a user saw. Any
/// vertical overlap is enough to require the chip, and only a box completely
/// outside the viewport may drop it.
#[test]
fn inline_composer_attachment_overlay_covers_rows_clipped_by_the_viewport() {
    let input_bounds = Bounds {
        origin: point(px(20.0), px(40.0)),
        size: Size {
            width: px(400.0),
            height: px(80.0),
        },
    };
    let clipped_at_top = Bounds {
        origin: point(px(32.0), px(28.0)),
        size: Size {
            width: px(160.0),
            height: px(20.0),
        },
    };
    let clipped_at_bottom = Bounds {
        origin: point(px(32.0), px(112.0)),
        size: Size {
            width: px(160.0),
            height: px(20.0),
        },
    };
    let below = Bounds {
        origin: point(px(32.0), px(208.0)),
        size: Size {
            width: px(160.0),
            height: px(20.0),
        },
    };

    assert!(composer_attachment_bounds_are_visible(
        clipped_at_top,
        input_bounds
    ));
    assert!(composer_attachment_bounds_are_visible(
        clipped_at_bottom,
        input_bounds
    ));
    assert!(!composer_attachment_bounds_are_visible(below, input_bounds));
}

#[test]
fn inline_composer_attachment_insertion_padding_is_not_submitted() {
    let attachment = inline_composer_attachment(1, "padded");
    let raw_text = format!(
        "before{}after",
        inline_composer_attachment_insertion(&attachment.marker)
    );

    let (text, attachments) = composer_submission_payload(&raw_text, &[attachment]);

    assert_eq!(text, "before after");
    assert_eq!(attachments[0].inline_text_offset, Some(6));
}

#[test]
fn composer_queue_edit_insertion_round_trips_attachment_positions() {
    let first = message_attachment("first", Some(5));
    let second = message_attachment("second", Some(10));
    let text = "alpha beta omega";

    let (raw_text, inline_attachments, serial) =
        composer_queue_edit_insertion(text, &[second, first], 40);

    assert_eq!(serial, 42);
    assert_eq!(
        inline_attachments
            .iter()
            .map(|attachment| attachment.attachment.label.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert!(raw_text.contains(COMPOSER_INLINE_ATTACHMENT_PREFIX));

    let (round_trip_text, round_trip_attachments) =
        composer_submission_payload(&raw_text, &inline_attachments);
    assert_eq!(round_trip_text, text);
    assert_eq!(
        round_trip_attachments
            .iter()
            .map(|attachment| attachment.label.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert_eq!(
        round_trip_attachments
            .iter()
            .map(|attachment| attachment.inline_text_offset)
            .collect::<Vec<_>>(),
        [Some(5), Some(10)]
    );
}

#[test]
fn sent_user_message_editor_uses_inline_attachment_markers_and_image_paste() {
    let source = crate::app::app_source();
    let begin = source
        .split_once("    fn begin_inline_user_message_edit(")
        .and_then(|(_, tail)| tail.split_once("\n    fn cancel_inline_user_message_edit("))
        .map(|(body, _)| body)
        .expect("sent-message edit initializer should remain inspectable");
    assert!(begin.contains("composer_queue_edit_insertion("));
    assert!(begin.contains("geometry: ComposerGeometry::default()"));

    let editor = source
        .split_once("    fn render_inline_user_message_editor(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_user_message_row("))
        .map(|(body, _)| body)
        .expect("sent-message editor should remain inspectable");
    assert!(editor.contains("capture_user_message_inline_attachment_edit"));
    assert!(editor.contains("capture_user_message_edit_paste"));
    assert!(editor.contains("geometry.input_bounds"));

    let overlay = source
        .split_once("    fn render_inline_composer_attachments(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_attachment_image_preview("))
        .map(|(body, _)| body)
        .expect("inline attachment overlay should remain inspectable");
    assert!(overlay.contains("self.inline_user_message_edit.as_ref()"));
    assert!(overlay.contains("self.user_message_edit_input.clone()"));

    let submit = source
        .split_once("    fn submit_inline_user_message_edit(")
        .and_then(|(_, tail)| tail.split_once("\n    fn replace_latest_user_message("))
        .map(|(body, _)| body)
        .expect("sent-message edit submission should remain inspectable");
    assert!(submit.contains("composer_submission_payload(&raw_text, &edit.attachments)"));
}

#[test]
fn composer_queue_edit_pastes_attachments_like_the_composer() {
    let source = crate::app::app_source();
    let queue = source
        .split_once("    fn render_composer_queue(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer("))
        .map(|(body, _)| body)
        .expect("composer queue renderer should remain inspectable");
    assert!(queue.contains("capture_composer_queue_edit_paste"));
    assert!(queue.contains("add_composer_queue_edit_paths"));
    assert!(
        queue.contains(
            "composer_submission_payload(&raw_text, &self.composer_queue_edit_attachments)"
        )
    );
    assert!(!queue.contains("|| attachment_count > 0"));

    let paste = source
        .split_once("    fn capture_composer_queue_edit_paste(")
        .and_then(|(_, tail)| tail.split_once("\n    fn capture_composer_copy("))
        .map(|(body, _)| body)
        .expect("queue edit paste handler should remain inspectable");
    assert!(paste.contains("self.composer_queue_editing_id.is_none()"));
    assert!(paste.contains("EntityInputHandler::marked_text_range(input, window, cx)"));
    assert!(paste.contains("ClipboardEntry::Image(image)"));
    assert!(paste.contains("ClipboardEntry::ExternalPaths(paths)"));
    assert!(paste.contains("add_composer_queue_edit_clipboard(metadata, window, cx)"));
    assert!(paste.contains("decode_html_data_image(&string.text)"));
    assert!(paste.contains("reveal_composer_cursor_after_layout"));

    let path = source
        .split_once("    fn add_composer_queue_edit_path(")
        .and_then(|(_, tail)| tail.split_once("\n    fn add_composer_queue_edit_image("))
        .map(|(body, _)| body)
        .expect("queue edit attachment insertion should remain inspectable");
    assert!(path.contains("self.composer_queue_editing_id.is_none()"));
    assert!(path.contains("self.composer_queue_edit_attachments"));
    assert!(path.contains("inline_composer_attachment_insertion(&marker)"));
}

#[test]
fn composer_queue_edit_uses_the_inline_attachment_overlay() {
    let source = crate::app::app_source();
    let queue = source
        .split_once("    fn render_composer_queue(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_composer("))
        .map(|(body, _)| body)
        .expect("composer queue renderer should remain inspectable");
    assert!(source.contains("composer_queue_edit_attachments"));
    assert!(queue.contains("composer_queue_edit_geometry.input_bounds"));
    assert!(queue.contains("capture_queue_inline_attachment_edit"));

    let overlay = source
        .split_once("    fn render_inline_composer_attachments(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_attachment_image_preview("))
        .map(|(body, _)| body)
        .expect("inline attachment overlay should remain inspectable");
    assert!(overlay.contains("self.composer_queue_editing_id.is_some()"));
    assert!(overlay.contains("self.composer_queue_edit_attachments.clone()"));
}

#[test]
fn inline_composer_attachment_overlay_is_opaque_and_below_the_sidebar() {
    let source = crate::app::app_source();
    let attachment_overlay = source
        .split_once("    fn render_inline_composer_attachments(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_attachment_image_preview("))
        .map(|(body, _)| body)
        .expect("inline attachment overlay should remain inspectable");
    assert!(attachment_overlay.contains("inline_tokens::inline_token_opaque_chip_bg("));
    assert!(attachment_overlay.contains(".bg(chip_bg)"));
    assert!(!attachment_overlay.contains(".bg(cx.theme().muted.opacity"));
    assert!(attachment_overlay.contains(".left(bounds.origin.x - px(1.0))"));
    assert!(attachment_overlay.contains(".w(px(token_width + 2.0))"));
    assert!(attachment_overlay.contains("f32::from(bounds.size.width).max(24.0)"));
    assert!(!attachment_overlay.contains("bounds.origin.x + px(2.0)"));
    assert!(!attachment_overlay.contains("f32::from(bounds.size.width) - 4.0"));

    let workbench_render = source
        .split_once("impl Render for VibexWorkbench")
        .map(|(_, body)| body)
        .expect("workbench renderer should remain inspectable");
    let attachments = workbench_render
        .find(".children(inline_composer_attachments)")
        .expect("inline attachment layer should be mounted");
    let sidebar = workbench_render
        .find(".when_some(floating_sidebar")
        .expect("floating sidebar layer should be mounted");
    assert!(attachments < sidebar);
}

#[test]
fn inline_composer_attachments_follow_text_order_and_strip_markers() {
    let first = inline_composer_attachment(1, "first");
    let second = inline_composer_attachment(2, "second");
    let raw_text = format!("alpha{}beta{}omega", first.marker, second.marker);

    let (text, attachments) =
        composer_submission_payload(&raw_text, &[second.clone(), first.clone()]);

    assert_eq!(text, "alpha beta omega");
    assert_eq!(
        attachments
            .iter()
            .map(|attachment| attachment.label.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert_eq!(attachments[0].inline_text_offset, Some(5));
    assert_eq!(attachments[1].inline_text_offset, Some(10));
    assert!(!text.contains(COMPOSER_INLINE_ATTACHMENT_PREFIX));
}

#[test]
fn inline_composer_attachment_without_marker_is_not_submitted() {
    let attachment = inline_composer_attachment(1, "removed");

    let (text, attachments) = composer_submission_payload("plain text", &[attachment]);

    assert_eq!(text, "plain text");
    assert!(attachments.is_empty());
}

#[test]
fn user_message_attachments_use_utf16_offsets_and_skip_token_spacing() {
    let attachment = message_attachment("unicode", Some(3));

    assert_eq!(
        user_message_inline_segments("🙂中 tail", std::slice::from_ref(&attachment),),
        vec![
            UserMessageInlineSegment::Text("🙂中".into()),
            UserMessageInlineSegment::Attachment(attachment),
            UserMessageInlineSegment::Text("tail".into()),
        ]
    );
}

#[test]
fn user_message_attachments_keep_offset_order_and_append_unpositioned_items() {
    let first = message_attachment("first", Some(5));
    let second = message_attachment("second", Some(10));
    let tail = message_attachment("tail", None);

    assert_eq!(
        user_message_inline_segments(
            "alpha beta gamma",
            &[second.clone(), tail.clone(), first.clone()],
        ),
        vec![
            UserMessageInlineSegment::Text("alpha".into()),
            UserMessageInlineSegment::Attachment(first),
            UserMessageInlineSegment::Text("beta".into()),
            UserMessageInlineSegment::Attachment(second),
            UserMessageInlineSegment::Text("gamma".into()),
            UserMessageInlineSegment::Attachment(tail),
        ]
    );
}

#[test]
fn user_message_inline_document_keeps_attachment_in_one_text_flow() {
    let attachment = message_attachment("paste", Some(5));
    let (source, image_attachments) = user_message_inline_document(
        "alpha tail",
        std::slice::from_ref(&attachment),
        locale::ResolvedLocale::En,
        Some("/tmp"),
    );

    assert!(!source.contains('\n'));
    assert_eq!(image_attachments.len(), 1);
    assert!(
        markdown_resources(&source)
            .iter()
            .any(|resource| !resource.image),
        "{source}"
    );
    assert_eq!(markdown_plain_text(&source), "alpha paste tail");
}

#[test]
fn user_message_file_attachment_opens_as_a_workspace_tab_target() {
    let attachment = MessageAttachment {
        label: "README.md".into(),
        mime_type: Some("text/markdown".into()),
        uri: Some("file:///work/vibex/README.md".into()),
        inline_text_offset: Some(0),
    };
    let (source, actions) = user_message_inline_document(
        "what is this?",
        std::slice::from_ref(&attachment),
        locale::ResolvedLocale::En,
        Some("/work/vibex"),
    );

    assert_eq!(actions.len(), 1);
    assert!(
        actions
            .values()
            .any(|action| { action == &UserMessageAttachmentAction::OpenFile("README.md".into()) })
    );
    assert!(
        markdown_resources(&source)
            .iter()
            .any(|resource| !resource.image),
        "{source}"
    );
}

#[test]
fn user_message_attachment_strip_stacks_pictures_above_files() {
    let source = crate::app::app_source();
    let strip = source
        .split_once("    fn render_user_message_attachment_strip(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Resolve one message picture"))
        .map(|(body, _)| body)
        .expect("attachment strip should remain inspectable");

    assert!(strip.contains("user_message_attachments_in_display_order"));
    assert!(strip.contains("image_tiles"));
    assert!(strip.contains("file_cards"));
    assert!(strip.contains(".flex_wrap()"));
    assert!(strip.contains(".justify_end()"));

    // Pictures are one row, files are the row beneath them, and the strip
    // hands both to the bubble from the same trailing edge.
    let image_row = strip
        .find(".when_some(image_row")
        .expect("the picture row should be drawn first");
    let file_row = strip
        .find(".when_some(file_row")
        .expect("the file row should follow the picture row");
    assert!(image_row < file_row);
}

#[test]
fn user_message_attachment_rows_wrap_into_lanes() {
    // A 500px column holds seven 64px pictures plus their gaps.
    assert_eq!(user_message_attachment_rows(7, 64.0, 500.0), 1);
    assert_eq!(user_message_attachment_rows(8, 64.0, 500.0), 2);
    // Two 232px file cards fit; the third starts a second lane.
    assert_eq!(user_message_attachment_rows(2, 232.0, 500.0), 1);
    assert_eq!(user_message_attachment_rows(3, 232.0, 500.0), 2);
    assert_eq!(user_message_attachment_rows(0, 232.0, 500.0), 0);
}

#[test]
fn user_message_attachment_type_label_prefers_extension_then_mime() {
    let pdf = MessageAttachment {
        label: "sales-dashboard.pdf".into(),
        mime_type: Some("application/pdf".into()),
        uri: None,
        inline_text_offset: None,
    };
    assert_eq!(
        user_message_attachment_type_label(&pdf, locale::ResolvedLocale::En).as_ref(),
        "PDF"
    );

    let zipped = MessageAttachment {
        label: "download".into(),
        mime_type: Some("application/zip".into()),
        uri: None,
        inline_text_offset: None,
    };
    assert_eq!(
        user_message_attachment_type_label(&zipped, locale::ResolvedLocale::En).as_ref(),
        "ZIP"
    );

    let bare = MessageAttachment {
        label: "untitled".into(),
        mime_type: None,
        uri: None,
        inline_text_offset: None,
    };
    assert_eq!(
        user_message_attachment_type_label(&bare, locale::ResolvedLocale::En).as_ref(),
        "File"
    );
}

#[test]
fn user_message_attachment_action_matches_the_inline_link() {
    let image = MessageAttachment {
        label: "shot.png".into(),
        mime_type: Some("image/png".into()),
        uri: Some("data:image/png;base64,AA".into()),
        inline_text_offset: Some(0),
    };
    assert!(matches!(
        user_message_attachment_action(&image, Some("/work/vibex")),
        Some(UserMessageAttachmentAction::PreviewImage(_))
    ));

    let file = MessageAttachment {
        label: "README.md".into(),
        mime_type: Some("text/markdown".into()),
        uri: Some("file:///work/vibex/README.md".into()),
        inline_text_offset: Some(0),
    };
    assert_eq!(
        user_message_attachment_action(&file, Some("/work/vibex")),
        Some(UserMessageAttachmentAction::OpenFile("README.md".into()))
    );

    // A plugin package beside the project is outside the workspace. Its
    // card still has to appear, so the action keeps the absolute path the
    // preview accepts for an external file.
    let outside = MessageAttachment {
        label: "dev.vibex.todo-1.1.0.vplug".into(),
        mime_type: None,
        uri: Some("file:///work/vibex-plugin/packages/dev.vibex.todo-1.1.0.vplug".into()),
        inline_text_offset: Some(0),
    };
    assert_eq!(
        user_message_attachment_action(&outside, Some("/work/vibex")),
        Some(UserMessageAttachmentAction::OpenFile(
            "/work/vibex-plugin/packages/dev.vibex.todo-1.1.0.vplug".into()
        ))
    );
}

#[test]
fn user_message_ui_surface_quote_renders_as_placeholder_card_action() {
    let surface_id = vibex_core::UiSurfaceId::parse("uisurf_quote_test".to_string()).unwrap();
    let quote = vibex_core::UiSurfaceQuoteReference {
        surface_id: surface_id.clone(),
        revision: 1,
        title: "性能分析卡片".to_string(),
        origin_label: "Agent UI".to_string(),
        selected_summary: Some("Row #2: 模块=crates/desktop-runtime".to_string()),
        selected_values: BTreeMap::new(),
    };
    let attachment = vibex_core::format_ui_surface_quote_attachment(&quote);
    assert_eq!(
        user_message_attachment_action(&attachment, Some("/work/vibex")),
        Some(UserMessageAttachmentAction::RevealUiSurface(
            surface_id.to_string()
        ))
    );

    let (doc_with_text, actions_with_text) = user_message_inline_document(
        "我点选的这行是什么？",
        std::slice::from_ref(&attachment),
        locale::ResolvedLocale::ZhCn,
        Some("/work/vibex"),
    );
    assert_eq!(doc_with_text, "我点选的这行是什么？");
    assert!(actions_with_text.is_empty());

    let (doc_only_quote, actions_only_quote) = user_message_inline_document(
        "",
        std::slice::from_ref(&attachment),
        locale::ResolvedLocale::ZhCn,
        Some("/work/vibex"),
    );
    assert!(doc_only_quote.contains("[性能分析卡片](vibex-attachment:0)"));
    assert_eq!(
        actions_only_quote.get("vibex-attachment:0"),
        Some(&UserMessageAttachmentAction::RevealUiSurface(
            surface_id.to_string()
        ))
    );
}

#[test]
fn user_message_file_card_uses_the_library_attachment_parts() {
    let source = crate::app::app_source();
    let card = source
        .split_once("fn render_user_message_file_card(")
        .and_then(|(_, tail)| tail.split_once("\nfn render_user_message_delivery_button("))
        .map(|(body, _)| body)
        .expect("file card helper should remain inspectable");

    assert!(card.contains("Attachment::new()"));
    assert!(card.contains("AttachmentMedia::new()"));
    assert!(card.contains("AttachmentContent::new()"));
    assert!(card.contains("AttachmentTitle::new("));
    assert!(card.contains("AttachmentDescription::new("));
    assert!(card.contains("AttachmentActions::new()"));
    assert!(card.contains("Button::new("));
    assert!(card.contains(".accessibility_label("));
}

#[test]
fn message_reactions_are_on_by_default_and_the_setting_is_wired() {
    let state = DesktopUiStateV1::default();
    assert!(state.message_reactions.enabled);

    let source = crate::app::app_source();
    assert!(source.contains("set_message_reactions_enabled"));
    assert!(source.contains("ui_state.message_reactions.enabled"));
    assert!(source.contains("agent().manager().set_message_reactions_enabled"));

    // The switch belongs to Session settings, not General.
    let general_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs");
    let general = general_ui
        .split_once("pub fn render_general_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_appearance_page("))
        .map(|(body, _)| body)
        .expect("NSH general settings should remain inspectable");
    assert!(!general.contains("SetMessageReactionsEnabled"));

    let workspace_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_workspace.rs");
    let session = workspace_ui
        .split_once("pub fn render_session_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_archived_page("))
        .map(|(body, _)| body)
        .expect("NSH session settings should remain inspectable");
    assert!(session.contains("SettingsCommand::SetMessageReactionsEnabled"));

    // Turning the feature off stops new reactions but does not hide the
    // ones already recorded on a message.
    let row = source
        .split_once("    fn render_user_message_row(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_message_row("))
        .map(|(body, _)| body)
        .expect("user message row should remain inspectable");
    assert!(!row.contains("message_reactions.enabled"));
}

#[test]
fn auto_update_session_title_is_on_by_default_and_wired_in_session_settings() {
    let state = DesktopUiStateV1::default();
    assert!(state.session.auto_update_session_title);

    let source = crate::app::app_source();
    assert!(source.contains("set_auto_update_session_title"));
    assert!(source.contains("ui_state.session.auto_update_session_title"));
    assert!(source.contains("agent().manager().set_auto_session_title_enabled"));

    let workspace_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_workspace.rs");
    let session = workspace_ui
        .split_once("pub fn render_session_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_archived_page("))
        .map(|(body, _)| body)
        .expect("NSH session settings should remain inspectable");
    assert!(session.contains("SettingsCommand::SetAutoUpdateSessionTitle"));
}

#[test]
fn user_message_reaction_comes_from_the_agent_notice() {
    let target = "item_user".to_string();
    let item_ids = vec![target.clone()];
    let notice = |sequence: i64, emoji: &str, target: &str| TimelineItem {
        id: TimelineItemId::new(),
        session_id: VibexSessionId::new(),
        sequence,
        timestamp_ms: 0,
        source: TimelineSource::System,
        kind: vibex_core::TimelineItemKind::SystemNotice,
        correlation_id: None,
        provider_correlation_id: Some(format!("{VIBEX_USE_REACTION_CORRELATION_PREFIX}{target}")),
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: Default::default(),
        payload: TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
            level: vibex_core::SystemNoticeLevel::Info,
            message: emoji.to_string(),
        }),
    };

    // No notice, no reaction.
    assert!(user_message_reaction_from_items(&item_ids, &[]).is_none());
    // A notice for another message does not decorate this one.
    let other = notice(10, "🔥", "item_other");
    assert!(user_message_reaction_from_items(&item_ids, &[other]).is_none());
    // The newest notice for this message wins, so the Agent can change it.
    let first = notice(11, "❤️", &target);
    let second = notice(12, "🫶", &target);
    assert_eq!(
        user_message_reaction_from_items(&item_ids, &[first, second]).as_deref(),
        Some("🫶")
    );
}

#[test]
fn predict_session_input_is_on_by_default_and_wired_in_session_settings() {
    let state = DesktopUiStateV1::default();
    assert!(state.session.predict_session_input);

    let source = crate::app::app_source();
    assert!(source.contains("set_predict_session_input"));
    assert!(source.contains("ui_state.session.predict_session_input"));
    assert!(source.contains("agent().manager().set_predicted_input_enabled"));

    let workspace_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_workspace.rs");
    let session = workspace_ui
        .split_once("pub fn render_session_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_archived_page("))
        .map(|(body, _)| body)
        .expect("NSH session settings should remain inspectable");
    assert!(session.contains("SettingsCommand::SetPredictSessionInput"));

    let reactions_pos = session
        .find("SettingsCommand::SetMessageReactionsEnabled")
        .expect("message reactions should live in Session extensions");
    let title_pos = session
        .find("SettingsCommand::SetAutoUpdateSessionTitle")
        .expect("auto-update session title should live in Session extensions");
    let predict_pos = session
        .find("SettingsCommand::SetPredictSessionInput")
        .expect("predict next input should live in Session extensions");
    let intelligent_ui_pos = session
        .find("SettingsCommand::SetIntelligentUiMode")
        .expect("intelligent UI should live in Session extensions");
    assert!(reactions_pos < title_pos);
    assert!(title_pos < predict_pos);
    assert!(predict_pos < intelligent_ui_pos);
}

#[test]
fn predicted_session_input_follows_newest_user_turn() {
    let session_id = VibexSessionId::new();
    let user_item = |sequence: i64, text: &str| TimelineItem {
        id: TimelineItemId::new(),
        session_id: session_id.clone(),
        sequence,
        timestamp_ms: 0,
        source: TimelineSource::User,
        kind: vibex_core::TimelineItemKind::UserMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: Default::default(),
        payload: TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
            text: text.to_string(),
            ..Default::default()
        }),
    };
    let notice = |sequence: i64, correlation: String, message: &str| TimelineItem {
        id: TimelineItemId::new(),
        session_id: session_id.clone(),
        sequence,
        timestamp_ms: 0,
        source: TimelineSource::System,
        kind: vibex_core::TimelineItemKind::SystemNotice,
        correlation_id: None,
        provider_correlation_id: Some(correlation),
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: Default::default(),
        payload: TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
            level: vibex_core::SystemNoticeLevel::Info,
            message: message.to_string(),
        }),
    };

    // No user message, no prediction.
    assert!(predicted_session_input_from_items(&[]).is_none());

    let first_user = user_item(1, "Run the tests");
    let reaction = notice(
        2,
        format!("{VIBEX_USE_REACTION_CORRELATION_PREFIX}{}", first_user.id),
        "👍",
    );
    let first_prediction = notice(
        3,
        format!(
            "{}{}",
            vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX,
            first_user.id
        ),
        "Fix the failing test",
    );
    let updated_prediction = notice(
        4,
        format!(
            "{}{}",
            vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX,
            first_user.id
        ),
        "Run clippy next",
    );

    let extracted = predicted_session_input_from_items(&[
        first_user.clone(),
        reaction.clone(),
        first_prediction.clone(),
        updated_prediction.clone(),
    ])
    .expect("latest prediction for the newest user message should be extracted");
    assert_eq!(extracted.item_id, updated_prediction.id.to_string());
    assert_eq!(extracted.text, "Run clippy next");
    assert!(!extracted.text.contains("[Tab]"));

    // Verify the bundled key-tab SVG icon asset and Esc-only dismissal path stay wired.
    let assets_source = include_str!("../../assets.rs");
    assert!(
        assets_source.contains(PREDICTED_INPUT_TAB_ICON_PATH),
        "key-tab icon asset path should remain registered in VibexAssets"
    );
    let app_source = crate::app::app_source();
    let backspace_fn = app_source
        .split_once("    fn capture_composer_backspace_action(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Escape on the session composer."))
        .map(|(body, _)| body)
        .expect("capture_composer_backspace_action should remain inspectable");
    assert!(
        !backspace_fn.contains("dismiss_active_predicted_session_input"),
        "Backspace must not dismiss active predicted input"
    );
    assert!(
        backspace_fn.contains("capture_inline_attachment_edit(InlineAttachmentEdit::Backspace"),
        "Backspace must keep inline attachment deletion wired"
    );
    let escape_fn = app_source
        .split_once("    fn capture_composer_escape_action(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Whether the suggestion popup"))
        .map(|(body, _)| body)
        .expect("capture_composer_escape_action should remain inspectable");
    assert!(
        escape_fn.contains("dismiss_active_predicted_session_input"),
        "Escape must remain wired to dismiss active predicted input"
    );

    // Once the user sends a newer message, the previous turn's prediction expires.
    let second_user = user_item(5, "Run clippy next");
    assert!(
        predicted_session_input_from_items(&[
            first_user,
            reaction,
            first_prediction,
            updated_prediction,
            second_user,
        ])
        .is_none()
    );
}

#[gpui::test]
fn predicted_session_input_dismisses_on_escape_only_not_backspace(cx: &mut gpui::TestAppContext) {
    cx.update(gpui_component::init);
    let workbench: Rc<RefCell<Option<Entity<VibexWorkbench>>>> = Rc::new(RefCell::new(None));
    let slot = workbench.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            VibexWorkbench::with_initial_state(None, DesktopUiStateV1::default(), None, window, cx)
        });
        *slot.borrow_mut() = Some(view.clone());
        Root::new(view, window, cx)
    });
    let workbench = workbench
        .borrow()
        .clone()
        .expect("the window should have built the workbench");

    let session_id = VibexSessionId::new();
    let user_item = TimelineItem {
        id: TimelineItemId::new(),
        session_id: session_id.clone(),
        sequence: 1,
        timestamp_ms: 0,
        source: TimelineSource::User,
        kind: vibex_core::TimelineItemKind::UserMessage,
        correlation_id: None,
        provider_correlation_id: None,
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: Default::default(),
        payload: TimelinePayload::UserMessage(vibex_core::UserMessagePayload {
            text: "Run the unit tests".to_string(),
            ..Default::default()
        }),
    };
    let predicted_item = TimelineItem {
        id: TimelineItemId::new(),
        session_id,
        sequence: 2,
        timestamp_ms: 1,
        source: TimelineSource::System,
        kind: vibex_core::TimelineItemKind::SystemNotice,
        correlation_id: None,
        provider_correlation_id: Some(format!(
            "{}{}",
            vibex_core::VIBEX_USE_PREDICTED_INPUT_CORRELATION_PREFIX,
            user_item.id
        )),
        redaction_state: vibex_core::TimelineRedactionState::None,
        execution_attribution: None,
        payload_depth: Default::default(),
        payload: TimelinePayload::SystemNotice(vibex_core::SystemNoticePayload {
            level: vibex_core::SystemNoticeLevel::Info,
            message: "Check clippy warnings".to_string(),
        }),
    };
    let predicted_id = predicted_item.id.to_string();

    cx.update(|window, cx| {
        workbench.update(cx, |this, cx| {
            this.timeline.items = vec![user_item, predicted_item];
            let input = this.ensure_composer_input(window, cx);
            assert_eq!(
                this.active_predicted_session_input().map(|p| p.item_id),
                Some(predicted_id.clone())
            );

            // Backspace in an empty composer must leave the predicted input active.
            this.capture_composer_backspace_action(window, cx);
            assert_eq!(
                this.active_predicted_session_input().map(|p| p.item_id),
                Some(predicted_id.clone()),
                "Backspace on an empty composer must not dismiss predicted input"
            );
            assert!(this.dismissed_predicted_inputs.is_empty());

            // Typing and deleting back to empty followed by Backspace also keeps it active.
            input.update(cx, |state, cx| {
                state.set_value("a", window, cx);
                state.set_value("", window, cx);
            });
            this.capture_composer_backspace_action(window, cx);
            assert_eq!(
                this.active_predicted_session_input().map(|p| p.item_id),
                Some(predicted_id.clone()),
                "Backspace after clearing text must not dismiss predicted input"
            );

            // Escape while the composer has text does not dismiss the prediction.
            input.update(cx, |state, cx| state.set_value("draft", window, cx));
            this.capture_composer_escape_action(window, cx);
            assert!(
                this.dismissed_predicted_inputs.is_empty(),
                "Escape with non-empty draft must not dismiss predicted input"
            );

            // Escape in an empty uncomposed composer dismisses the predicted input cleanly.
            input.update(cx, |state, cx| state.set_value("", window, cx));
            this.capture_composer_escape_action(window, cx);
            assert!(
                this.active_predicted_session_input().is_none(),
                "Escape in an empty uncomposed composer must dismiss predicted input"
            );
            assert!(this.dismissed_predicted_inputs.contains(&predicted_id));
        });
    });
}

#[test]
fn inline_composer_file_attachments_use_the_multi_tab_open_path() {
    let source = crate::app::app_source();
    let renderer = source
        .split_once("    fn render_inline_composer_attachments(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_attachment_image_preview("))
        .map(|(body, _)| body)
        .expect("inline attachment renderer should remain inspectable");

    assert!(renderer.contains("self.composer_attachment_tab_path(&attachment)"));
    assert!(renderer.contains("this.open_composer_attachment_in_tab("));
    assert!(renderer.contains("this.open_attachment_preview("));
}

#[test]
fn image_editor_is_limited_to_unsent_composer_attachments() {
    let source = crate::app::app_source();
    let composer = source
        .split_once("    fn render_inline_composer_attachments(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_attachment_image_preview("))
        .map(|(body, _)| body)
        .expect("composer attachment renderer should remain inspectable");
    let timeline = source
        .split_once("UserMessageAttachmentAction::PreviewImage(attachment) =>")
        .map(|(_, body)| body)
        .expect("sent attachment preview action should remain inspectable");

    let message_preview = source
        .split_once("    fn open_message_attachment_preview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn open_attachment_preview("))
        .map(|(body, _)| body)
        .expect("sent attachment preview helper should remain inspectable");

    assert!(composer.contains("this.open_attachment_preview("));
    assert!(composer.contains("true,"));
    assert!(timeline.contains("this.open_message_attachment_preview(attachment, window, cx)"));
    // A sent message's picture is never editable, however it reached the
    // message: another client's bytes are not the composer's unsent draft.
    assert!(
        message_preview
            .contains("self.open_message_attachment_preview_without_window(attachment, cx)")
    );
    assert!(
        message_preview.contains(
            "self.open_attachment_preview_without_window(composer_attachment, false, cx)"
        )
    );
}

#[test]
fn image_editor_exposes_every_requested_tool() {
    let source = crate::app::app_source();
    let editor = source
        .split_once("    fn render_attachment_image_preview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_timeline_turn("))
        .map(|(body, _)| body)
        .expect("image editor renderer should remain inspectable");

    assert!(editor.contains("format!(\"attachment-edit-tool-{}\", tool.id())"));
    for tool_id in ImageEditTool::ALL.map(ImageEditTool::id) {
        assert!(!tool_id.is_empty(), "image editor tool id must be stable");
    }
    assert!(editor.contains("ImageEditTool::ALL.into_iter()"));
    assert!(editor.contains("ImageEditTool::Text"));
    assert!(editor.contains("rectangle-outline.svg"));
    assert!(editor.contains("circle-outline.svg"));
    assert!(editor.contains("mosaic.svg"));
    assert!(editor.contains("undo-attachment-edit"));
    assert!(editor.contains("redo-attachment-edit"));
    assert!(editor.contains("cancel-attachment-edit"));
    assert!(editor.contains("finish-attachment-edit"));
}

#[test]
fn image_editor_paints_working_pixels_without_a_per_sample_png_round_trip() {
    let source = crate::app::app_source();

    // The gesture handlers used to hand every pointer sample through
    // `encode_editor_image` + `Image::from_bytes` and let the `img()`
    // element decode it asynchronously. That is what froze the window on a
    // large picture, and what blinked the picture away between decodes:
    // `img()` had no pixels to paint for the frames in between.
    for handler in [
        "    fn begin_attachment_edit_gesture(",
        "    fn update_attachment_edit_gesture(",
        "    fn finish_attachment_edit_gesture(",
    ] {
        let body = source
            .split_once(handler)
            .and_then(|(_, tail)| tail.split_once("\n    fn "))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{handler} should remain inspectable"));
        assert!(
            !body.contains("encode_editor_image("),
            "{handler} must not encode the working image on the pointer path"
        );
    }

    // The renderer draws the uploaded working image, and the image is
    // brought up to date once per frame by the render itself.
    let editor = source
        .split_once("    fn render_attachment_image_preview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_timeline_turn("))
        .map(|(body, _)| body)
        .expect("image editor renderer should remain inspectable");
    assert!(editor.contains("self.release_preview_textures(window)"));
    assert!(editor.contains("self.sync_attachment_editor_texture()"));
    assert!(editor.contains(".rendered"));
    assert!(!editor.contains("edited_image"));

    let sync = source
        .split_once("    fn sync_attachment_editor_texture(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("working-image sync should remain inspectable");
    assert!(sync.contains("replace_rendered"));
    assert!(sync.contains("revision"));
}

#[test]
fn working_image_textures_are_released_after_the_frame_that_drew_them() {
    let source = crate::app::app_source();
    // Every replacement mints a new sprite-atlas id; dropping the old tile
    // before the frame that drew it has been presented erases the picture
    // under the cursor. The queue is drained at the start of the next
    // frame's render, and the renderer passes the window through for that.
    let render = source
        .split_once("    fn render_attachment_image_preview(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_timeline_turn("))
        .map(|(body, _)| body)
        .expect("image editor renderer should remain inspectable");
    let entry = source
        .split_once("impl Render for VibexWorkbench")
        .map(|(_, body)| body)
        .expect("workbench renderer should remain inspectable");
    let release = source
        .split_once("    fn release_preview_textures(")
        .and_then(|(_, tail)| tail.split_once("\n    fn "))
        .map(|(body, _)| body)
        .expect("texture release should remain inspectable");
    assert!(entry.contains("self.render_attachment_image_preview(window, cx)"));
    assert!(render.contains("release_preview_textures"));
    assert!(render.contains(".rendered"));
    assert!(release.contains("take_pending_textures"));
    assert!(release.contains("drop_image"));
}

#[test]
fn shortcuts_settings_render_keycaps_with_a_raw_text_fallback() {
    let general_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs");
    let page = general_ui
        .split_once("pub fn render_shortcuts_page(")
        .map(|(_, tail)| tail)
        .expect("NSH shortcuts page should remain inspectable");

    assert!(
        page.contains("item.current_binding.clone()"),
        "the shortcut value should render as a tonal keycap pill"
    );
    assert!(
        page.contains("ActiveSettingsModal::EditShortcut"),
        "clicking the keycap should open the edit modal"
    );
    assert!(
        page.contains("SettingsCommand::ResetShortcut("),
        "overridden shortcuts should offer an inline reset action"
    );
}

#[test]
fn shortcut_dialog_keeps_one_input_entity_across_dialog_repaints() {
    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let dialog = modals_ui
        .split_once("fn render_edit_shortcut_modal(")
        .and_then(|(_, tail)| tail.split_once("fn render_connections_add_ssh_modal("))
        .map(|(body, _)| body)
        .expect("the NSH shortcut edit modal should remain inspectable");

    assert!(
        dialog.contains("signals.shortcut_draft"),
        "the shortcut input draft should live in a persistent NSH signal across repaints"
    );
    assert!(
        dialog.contains("snap.shortcuts.validation_error"),
        "a rejected chord should be reported inside the modal"
    );
    assert!(
        dialog.contains("SettingsCommand::SaveShortcut"),
        "saving the modal must dispatch SaveShortcut"
    );
    assert!(
        dialog.contains("SettingsCommand::ResetShortcut"),
        "the modal should allow resetting the shortcut to its default"
    );
}

/// A dialog builder is evaluated again on every repaint, so an input created
/// inside one is replaced — focus handle and text included — as soon as the
/// user types, which makes the field impossible to edit. Every GPUI dialog
/// field therefore has to exist before the dialog opens, and NSH modals keep
/// their draft in reactive signals.
#[test]
fn dialog_inputs_are_created_before_their_dialog_opens() {
    let source = crate::app::app_source();
    let dialogs = [
        (
            "    fn prompt_rename_composer_terminal(",
            "\n    fn open_local_history_import_dialog(",
            "terminal rename",
            "input.set_selected_range(0..selection_end, cx)",
        ),
        (
            "    fn prompt_runtime_feature_value(",
            "\n    fn choose_new_session_agent(",
            "runtime feature value",
            "input.set_selected_range(0..selection_end, cx)",
        ),
    ];
    for (start, end, label, focus_assertion) in dialogs {
        let body = source
            .split_once(start)
            .and_then(|(_, tail)| tail.split_once(end))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("the {label} dialog should remain inspectable"));
        let input_creation = body
            .find("let input = cx.new(")
            .unwrap_or_else(|| panic!("the {label} input should be created once"));
        let dialog_open = body
            .find("window.open_dialog(cx")
            .unwrap_or_else(|| panic!("the {label} dialog should open after its input exists"));
        assert!(
            input_creation < dialog_open,
            "{label}: the input entity must be created outside the dialog builder"
        );
        assert!(
            !body[dialog_open..].contains("cx.new("),
            "{label}: the dialog builder must not replace the input entity on every repaint"
        );
        assert!(
            body.contains("window.on_next_frame(move |window, cx|"),
            "{label}: the input should take focus after the dialog's focus trap mounts"
        );
        assert!(
            body.contains(focus_assertion),
            "{label}: the field should be ready to type into"
        );
    }

    // Custom shell input now lives inside NSH's reactive signal-backed modal.
    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let custom_shell = modals_ui
        .split_once("fn render_custom_shell_modal(")
        .and_then(|(_, tail)| tail.split_once("fn render_edit_shortcut_modal("))
        .map(|(body, _)| body)
        .expect("the NSH custom shell modal should remain inspectable");
    assert!(custom_shell.contains("signals.custom_shell_draft"));
    assert!(custom_shell.contains("SettingsCommand::SetTerminalShell("));
}

/// One label serves the shortcuts page, the settings search, and the command
/// palette, so an untranslated entry shows up as English copy on three
/// otherwise translated surfaces. The palette shipped exactly that bug: the
/// label table had hardcoded English for most actions.
#[test]
fn every_foundation_shortcut_is_named_in_the_active_language() {
    let en = locale::strings(locale::ResolvedLocale::En);
    for strings in [
        locale::strings(locale::ResolvedLocale::ZhCn),
        locale::strings(locale::ResolvedLocale::ZhTw),
    ] {
        for (action, _) in FOUNDATION_SHORTCUTS {
            // "Vibex" and "Bot SayGo" are unified product names kept in every
            // locale; nothing else may stay Latin.
            let label = shortcut_action_label(action, strings)
                .replace("Vibex", "")
                .replace("Bot SayGo", "");
            assert!(
                !label.chars().any(|c| c.is_ascii_alphabetic()),
                "{action} still reads English in {}: {label}",
                strings.locale.tag(),
            );
            let group = shortcut_action_group(action, strings).replace("Bot SayGo", "");
            assert!(
                !group.chars().any(|c| c.is_ascii_alphabetic()),
                "{action} still has an English group in {}: {group}",
                strings.locale.tag(),
            );
            assert_ne!(
                shortcut_action_label(action, en),
                shortcut_action_label(action, strings),
                "{action} has one label for every locale",
            );
        }
    }
}

#[gpui::test]
fn image_edit_shortcuts_bind_undo_and_redo_without_stealing_text_input_chords(
    cx: &mut gpui::TestAppContext,
) {
    assert!(shortcut_is_valid(
        UNDO_IMAGE_EDIT_SHORTCUT,
        gpui::OperatingSystem::Linux
    ));
    assert!(shortcut_is_valid(
        REDO_IMAGE_EDIT_SHORTCUT,
        gpui::OperatingSystem::Linux
    ));

    let mut keystrokes: Vec<&str> = FOUNDATION_SHORTCUTS.iter().map(|(_, key)| *key).collect();
    let total = keystrokes.len();
    keystrokes.sort_unstable();
    keystrokes.dedup();
    assert_eq!(
        keystrokes.len(),
        total,
        "foundation shortcut defaults must stay conflict free"
    );

    let english = locale::strings(locale::ResolvedLocale::En);
    for action in ["undo_image_edit", "redo_image_edit"] {
        assert!(
            FOUNDATION_SHORTCUTS.iter().any(|(name, _)| *name == action),
            "{action} must be remappable from the shortcuts settings page"
        );
        assert_ne!(action_name(action), "vibex::NoAction");
        assert_ne!(shortcut_action_label(action, english), "Shortcut");
        assert_ne!(shortcut_action_group(action, english), "Vibex");
        let mut bindings = Vec::new();
        cx.update(|cx| bind_action(&mut bindings, "ctrl-z", action, false, cx));
        assert_eq!(bindings.len(), 1, "{action} must resolve to a key binding");
    }

    let source = crate::app::app_source();
    let workbench = source
        .split_once(".id(\"vibex-foundation\")")
        .and_then(|(_, tail)| tail.split_once(".capture_key_down("))
        .map(|(body, _)| body)
        .expect("workbench action handlers should remain inspectable");
    assert!(workbench.contains(".on_action(cx.listener(Self::on_undo_image_edit))"));
    assert!(workbench.contains(".on_action(cx.listener(Self::on_redo_image_edit))"));

    let handlers = source
        .split_once("    fn attachment_edit_shortcuts_active(")
        .and_then(|(_, tail)| tail.split_once("\n    fn select_attachment_edit_tool("))
        .map(|(body, _)| body)
        .expect("image edit shortcut handlers should remain inspectable");
    assert!(handlers.contains("is_focused(window)"));
    assert_eq!(
        handlers.matches("cx.propagate();").count(),
        2,
        "undo and redo must both fall through when the image editor is not active"
    );
}

#[test]
fn user_message_segments_preserve_original_whitespace_without_attachments() {
    let text = "first line\n\n  indented text  \nlast line";

    assert_eq!(
        user_message_inline_segments(text, &[]),
        vec![UserMessageInlineSegment::Text(text.into())]
    );
}

#[test]
fn attachment_preview_image_format_prefers_mime_and_falls_back_to_extension() {
    assert_eq!(
        attachment_preview_image_format(std::path::Path::new("image.unknown"), Some("image/png")),
        Some(ImageFormat::Png)
    );
    assert_eq!(
        attachment_preview_image_format(std::path::Path::new("image.JPEG"), None),
        Some(ImageFormat::Jpeg)
    );
    assert_eq!(
        attachment_preview_image_format(std::path::Path::new("image.svg"), None),
        Some(ImageFormat::Svg)
    );
    assert_eq!(
        attachment_preview_image_format(std::path::Path::new("image.bin"), None),
        None
    );
}

#[test]
fn image_preview_fit_and_zoom_match_tauri_bounds() {
    assert_eq!(
        fitted_attachment_preview_size(Some((1_600, 800)), 800.0, 600.0),
        (800.0, 400.0)
    );
    assert_eq!(
        fitted_attachment_preview_size(Some((200, 100)), 800.0, 600.0),
        (200.0, 100.0)
    );
    assert_eq!(clamp_attachment_preview_zoom(0.0), 0.25);
    assert_eq!(clamp_attachment_preview_zoom(1.0), 1.0);
    assert_eq!(clamp_attachment_preview_zoom(8.0), 4.0);
    assert_eq!(
        clamp_attachment_preview_pan(120.0, -80.0, 800.0, 400.0, 800.0, 600.0),
        (0.0, 0.0)
    );
    assert_eq!(
        clamp_attachment_preview_pan(900.0, -500.0, 1_600.0, 1_200.0, 800.0, 600.0),
        (400.0, -300.0)
    );

    let zoomed = attachment_image_preview_layout(Some((1_600, 800)), 2.0, 848.0, 728.0);
    assert_eq!(zoomed.viewport_width, 800.0);
    assert_eq!(zoomed.viewport_height, 600.0);
    assert_eq!(zoomed.image_width, 1_600.0);
    assert_eq!(zoomed.image_height, 800.0);
    assert!(zoomed.can_pan());
    assert_eq!(zoomed.clamp_pan(900.0, -500.0), (400.0, -100.0));

    let expanded = attachment_image_preview_layout(Some((1_600, 800)), 1.0, 2_048.0, 1_024.0);
    assert!(!expanded.can_pan());
    assert_eq!(expanded.clamp_pan(120.0, -80.0), (0.0, 0.0));
}

#[test]
fn image_hover_preview_uses_tauri_viewport_margins() {
    assert_eq!(
        composer_image_hover_preview_max_size(360.0, 620.0),
        (336.0, 288.0)
    );
    assert_eq!(
        composer_image_hover_preview_max_size(120.0, 100.0),
        (160.0, 120.0)
    );
}

#[test]
fn new_session_title_uses_shared_whitespace_and_unicode_bounds() {
    assert_eq!(
        session_title_from_first_message("  hello\nworld  ", &[]),
        Some("hello world".into())
    );
    assert_eq!(session_title_from_first_message(" \n\t ", &[]), None);
    let title = session_title_from_first_message(&"你".repeat(121), &[]).unwrap();
    assert_eq!(title.chars().count(), 120);
}

#[test]
fn a_first_message_of_only_a_picture_names_the_session() {
    // The reported bug: a pasted screenshot and no prose left the row
    // nameless, because the title was read from the text alone. The label
    // the composer drew is what the row has to wear.
    let pasted = MessageAttachment {
        label: "粘贴的图片.png".to_string(),
        mime_type: Some("image/png".to_string()),
        uri: Some("file:///tmp/pasted.png".to_string()),
        inline_text_offset: Some(0),
    };
    assert_eq!(
        session_title_from_first_message("", std::slice::from_ref(&pasted)),
        Some("粘贴的图片.png".into())
    );
    // And prose with a picture keeps both, in the order they were written.
    let with_text = MessageAttachment {
        inline_text_offset: Some(12),
        ..pasted.clone()
    };
    assert_eq!(
        session_title_from_first_message("look at this  and this", &[with_text]),
        Some("look at this 粘贴的图片.png and this".into())
    );
}

#[test]
fn agent_session_fallback_title_matches_the_manager_default() {
    assert_eq!(agent_session_fallback_title("codex"), "codex session");
}

#[test]
fn new_session_snapshots_keep_the_optimistic_title_until_a_real_title_arrives() {
    let source = crate::app::app_source();
    let upsert = source
        .split_once("    fn upsert_session_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn session_turn_pending("))
        .map(|(body, _)| body)
        .expect("session snapshot upsert should remain inspectable");
    assert!(upsert.contains("self.reconcile_pending_new_session_title(session);"));

    let reconcile = source
        .split_once("    fn reconcile_pending_new_session_title(")
        .and_then(|(_, tail)| tail.split_once("\n    fn upsert_session_snapshot("))
        .map(|(body, _)| body)
        .expect("pending-title reconciliation should remain inspectable");
    assert!(reconcile.contains("agent_session_fallback_title(&session.agent_id)"));
    assert!(reconcile.contains("pending_new_session_titles"));
    // The optimistic new-session row is itself a non-fallback snapshot;
    // releasing the recorded title on any non-fallback title would drop
    // the record before the manager's fallback snapshot ever arrives.
    assert!(reconcile.contains("self.registered_session(session.id.as_str()).is_some()"));

    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("new-session submission should remain inspectable");
    assert!(submit.contains("pending_new_session_titles"));

    // The authoritative list is re-read on every sidebar invalidation and
    // answers with whole rows, so it has to pass through the same
    // reconciliation as a live snapshot. Without it the manager's
    // `<agent> session` placeholder replaced the prompt-derived name on
    // every refresh, which is what made the title alternate.
    let overview = source
        .split_once("    fn load_agent_overview(")
        .and_then(|(_, tail)| tail.split_once("\n    pub(crate) fn refresh_workspace_contexts("))
        .map(|(body, _)| body)
        .expect("agent overview should remain inspectable");
    assert!(
        overview.contains(".map(|session| this.reconcile_pending_new_session_title(session))"),
        "a list read must not put the placeholder back on a named row"
    );
}

/// A row that still carries the manager's `<agent> session` placeholder is
/// named by what the reader typed, and never by the placeholder itself.
#[test]
fn a_placeholder_title_falls_back_to_the_readers_own_text() {
    let source = crate::app::app_source();
    let typed = source
        .split_once("    fn typed_session_title(&self, session: &AgentSession)")
        .and_then(|(_, tail)| tail.split_once("\n    fn upsert_session_snapshot("))
        .map(|(body, _)| body)
        .expect("the typed-title fallback should remain inspectable");
    // A name an Agent supplied is a real title: it must win over a draft
    // that happens to still be sitting in the composer.
    assert!(
        typed.contains("if session.title != agent_session_fallback_title(&session.agent_id) {")
    );
    assert!(typed.contains("normalize_agent_session_title(draft.content.text())"));
    assert!(
        typed.contains("session_title_from_first_message(&message.text, &message.attachments)")
    );

    let row = source
        .split_once("        let row_title = if is_focal {")
        .map(|(_, tail)| tail)
        .expect("the sidebar row title should remain inspectable");
    let row = &row[..row.find(';').expect("the row title ends its statement")];
    assert!(
        row.contains(".or_else(|| self.typed_session_title(session))"),
        "the row itself must never fall back to the placeholder"
    );
}

#[test]
fn collapse_all_restores_by_snapshot_even_if_the_collapsed_set_changes() {
    let project_ids = ["workspace-a", "workspace-b"]
        .into_iter()
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    let mut collapsed_ids = ["workspace-a"]
        .into_iter()
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    let mut restore_snapshot = None;

    toggle_sidebar_project_collapse_all(&mut collapsed_ids, &mut restore_snapshot, &project_ids);
    assert_eq!(collapsed_ids, project_ids);
    assert_eq!(
        restore_snapshot,
        Some(["workspace-a"].into_iter().map(str::to_string).collect())
    );

    collapsed_ids.remove("workspace-b");
    toggle_sidebar_project_collapse_all(&mut collapsed_ids, &mut restore_snapshot, &project_ids);

    assert_eq!(
        collapsed_ids,
        ["workspace-a"].into_iter().map(str::to_string).collect()
    );
    assert_eq!(restore_snapshot, None);
}

#[test]
fn locating_a_session_reveals_the_required_sidebar_ancestors() {
    let mut collapsed_projects = ["project-a", "project-b"]
        .into_iter()
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    let mut collapsed_workspaces = ["workspace-a", "workspace-b"]
        .into_iter()
        .map(str::to_string)
        .collect::<BTreeSet<_>>();

    assert!(reveal_sidebar_session(
        &mut collapsed_projects,
        &mut collapsed_workspaces,
        "project-a",
        "workspace-a",
        SidebarHierarchyMode::Compact,
    ));
    assert!(!collapsed_projects.contains("project-a"));
    assert!(collapsed_workspaces.contains("workspace-a"));

    collapsed_projects.insert("project-a".into());
    assert!(reveal_sidebar_session(
        &mut collapsed_projects,
        &mut collapsed_workspaces,
        "project-a",
        "workspace-a",
        SidebarHierarchyMode::Detailed,
    ));
    assert!(!collapsed_projects.contains("project-a"));
    assert!(!collapsed_workspaces.contains("workspace-a"));
    assert!(collapsed_projects.contains("project-b"));
    assert!(collapsed_workspaces.contains("workspace-b"));
}

#[test]
fn sidebar_locate_button_targets_the_selected_session_row() {
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_toolbar_more_menu("))
        .map(|(body, _)| body)
        .expect("sidebar renderer should remain inspectable");
    // The multi-select filter moved into a popover surface of its own, so
    // the toolbar row names the popover and the button lives one function
    // away. Both are what the reader sees, so both are pinned here.
    let filter = sidebar
        .find("self.render_sidebar_session_filter_popover(")
        .expect("session filter control should exist");
    let filter_surface = source
        .split_once("    fn render_sidebar_session_filter_popover(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_agent_sidebar("))
        .map(|(body, _)| body)
        .expect("session filter surface should remain inspectable");
    assert!(
        filter_surface.contains("Button::new(\"sidebar-session-filter\")"),
        "the filter popover should carry the toolbar button"
    );
    let collapse = sidebar
        .find("Button::new(\"sidebar-collapse-all\")")
        .expect("collapse control should exist");
    let locate = sidebar
        .find("Button::new(\"sidebar-locate-session\")")
        .expect("locate control should exist");
    let more = sidebar
        .find("Button::new(\"sidebar-toolbar-more\")")
        .expect("more control should exist");
    let create = sidebar
        .find("Button::new(\"sidebar-new-project\")")
        .expect("project creation control should exist");

    assert!(more < filter && filter < collapse && collapse < locate && locate < create);
    // The palette replaced the sidebar's session search: it searches far
    // more than sessions now, so it belongs to the workbench chrome rather
    // than to one project toolbar.
    assert!(!sidebar.contains("sidebar-search-sessions"));
    assert!(!sidebar.contains("Button::new(\"sidebar-new-folder\")"));
    assert!(!sidebar.contains("Button::new(\"sidebar-toggle-hierarchy\")"));
    assert!(!sidebar.contains("Button::new(\"sidebar-toggle-batch\")"));
    assert!(!sidebar.contains("Button::new(\"sidebar-import-sessions\")"));
    assert!(sidebar.contains("icons/vibex/crosshair.svg"));
    assert!(sidebar.contains(".disabled(self.selected_session_id.is_none())"));
    assert!(sidebar.contains("this.locate_selected_session(window, cx)"));
    assert!(sidebar.contains(".id(\"sidebar-session-list-container\")"));
    assert!(sidebar.contains(".track_scroll(&self.sidebar_scroll)"));
    assert!(sidebar.contains(".pinned_scrollbar(&self.sidebar_scroll, ScrollbarAxis::Vertical)"));
    assert!(sidebar.contains("self.ensure_sidebar_list_view(cx)"));

    let more_menu = source
        .split_once("    fn build_sidebar_toolbar_more_menu(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_project_menu("))
        .map(|(body, _)| body)
        .expect("sidebar toolbar more menu should remain inspectable");
    assert!(more_menu.contains("New Folder"));
    assert!(more_menu.contains("Switch to workspace view"));
    assert!(more_menu.contains("Switch to session view"));
    assert!(more_menu.contains("state.strings.sidebar_batch"));
    assert!(more_menu.contains("state.strings.sidebar_import_sessions"));

    let locator = source
        .split_once("    fn locate_selected_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn toggle_sidebar_hierarchy_mode("))
        .map(|(body, _)| body)
        .expect("selected-session locator should remain inspectable");
    assert!(locator.contains("sidebar_scroll.set_offset(point(px(0.0), offset.y));"));
    assert!(locator.contains("if revealed"));
    assert!(locator.contains("window.on_next_frame(scroll_to_selected);"));

    let session = source
        .split_once("    fn render_sidebar_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn render_new_session_panel("))
        .map(|(body, _)| body)
        .expect("sidebar session renderer should remain inspectable");
    assert!(
        session.contains(
            ".anchor_scroll(selected.then(|| self.selected_session_scroll_anchor.clone()))"
        )
    );
}

#[test]
fn sidebar_batch_mode_exposes_an_exit_control() {
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_toolbar_more_menu("))
        .map(|(body, _)| body)
        .expect("sidebar renderer should remain inspectable");
    let batch = sidebar
        .split_once(".when(self.sidebar_batch_mode, |this| {")
        .and_then(|(_, tail)| tail.split_once("\n            .child("))
        .map(|(body, _)| body)
        .expect("batch toolbar should remain inspectable");

    assert!(batch.contains("h_flex()\n                                        .gap_1()\n                                        .flex_none()"));
    assert!(batch.contains("Button::new(\"sidebar-exit-batch\")"));
    assert!(batch.contains(".icon(IconName::Close)"));
    assert!(batch.contains(".tooltip(strings.sidebar_exit_batch)"));
    assert!(batch.contains("this.toggle_sidebar_batch_mode(cx)"));
}

/// The batch bar archives everything the checkboxes hold. The item sits
/// with the selection controls, and the destructive lane keeps its own row
/// at the bottom of the bar.
#[test]
fn sidebar_batch_bar_archives_the_selection() {
    let source = crate::app::app_source();
    let sidebar = source
        .split_once("    fn render_agent_sidebar(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_sidebar_toolbar_more_menu("))
        .map(|(body, _)| body)
        .expect("sidebar renderer should remain inspectable");
    let archive = sidebar
        .split_once("Button::new(\"sidebar-archive-selected\")")
        .and_then(|(_, tail)| tail.split_once("Button::new(\"sidebar-delete-selected\")"))
        .map(|(body, _)| body)
        .expect("the batch bar should offer archiving the selection");

    assert!(archive.contains(".icon(sidebar_icon(\"icons/vibex/package.svg\"))"));
    assert!(archive.contains(".label(strings.sidebar_archive_selected)"));
    assert!(archive.contains(".disabled(selected_count == 0)"));
    assert!(archive.contains("this.archive_selected_sessions(cx)"));
}

#[test]
fn packaged_release_channel_cannot_be_changed_at_runtime() {
    assert_eq!(
        resolve_release_channel(Some("preview"), None).unwrap(),
        ReleaseChannel::Preview
    );
    assert_eq!(
        resolve_release_channel(Some("rc"), Some("RC")).unwrap(),
        ReleaseChannel::ReleaseCandidate
    );
    assert_eq!(
        resolve_release_channel(Some("stable"), None).unwrap(),
        ReleaseChannel::Stable
    );
    let error = resolve_release_channel(Some("rc"), Some("stable")).unwrap_err();
    assert_eq!(error.code, "release_channel_override_rejected");
}

#[test]
fn stable_channel_requires_an_explicit_stable_build() {
    assert_eq!(
        resolve_release_channel(None, None).unwrap(),
        ReleaseChannel::Preview
    );
    assert_eq!(
        resolve_release_channel(None, Some("rc")).unwrap(),
        ReleaseChannel::ReleaseCandidate
    );
    let error = resolve_release_channel(None, Some("stable")).unwrap_err();
    assert_eq!(error.code, "stable_channel_requires_release_build");
    let error = resolve_release_channel(Some("nightly"), None).unwrap_err();
    assert_eq!(error.code, "release_channel_invalid");
}

#[test]
fn font_controls_stay_inside_the_persisted_contract() {
    assert_eq!(adjust_u16(12, -1, 12, 24), 12);
    assert_eq!(adjust_u16(24, 1, 12, 24), 24);
    assert_eq!(adjust_u16(400, 100, 100, 900), 500);
    assert_eq!(adjust_u16(100, -100, 100, 900), 100);
}

#[test]
fn settings_search_shortcuts_and_appearance_controls_stay_wired() {
    let source = crate::app::app_source();
    let bindings = source
        .split_once("pub fn bind_foundation_keys(")
        .and_then(|(_, tail)| tail.split_once("\n/// Shortcut text is user data"))
        .map(|(body, _)| body)
        .expect("foundation keybindings should remain inspectable");
    assert!(bindings.contains("Some(\"SettingsDialog && !Input\")"));
    assert!(bindings.contains("\"secondary-f\""));
    assert!(bindings.contains("FocusSettingsSearch"));

    let general_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs");
    let appearance = general_ui
        .split_once("pub fn render_appearance_page(")
        .map(|(_, tail)| tail)
        .expect("NSH appearance page should remain inspectable");
    assert!(appearance.contains("snap.theme_palette_cards"));
    assert!(appearance.contains("SettingsCommand::SetWindowScalePercent("));
    assert!(appearance.contains("SettingsCommand::SetTerminalOpacityPercent("));
    assert!(appearance.contains("SettingsCommand::SetBackgroundImageDimPercent("));
}

#[gpui::test]
fn bind_foundation_keys_loads_settings_search_shortcuts_without_panicking(cx: &mut TestAppContext) {
    cx.update(bind_foundation_keys);

    struct SettingsShortcutProbe {
        focus_handle: FocusHandle,
        focused_search_count: usize,
    }

    impl Render for SettingsShortcutProbe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .key_context("SettingsDialog")
                .track_focus(&self.focus_handle)
                .on_action(cx.listener(|this, _: &FocusSettingsSearch, _, _| {
                    this.focused_search_count += 1;
                }))
        }
    }

    let (view, cx) = cx.add_window_view(|_, cx| SettingsShortcutProbe {
        focus_handle: cx.focus_handle(),
        focused_search_count: 0,
    });
    cx.update(|window, app| {
        let focus_handle = view.read(app).focus_handle.clone();
        focus_handle.focus(window, app);
    });
    cx.run_until_parked();

    cx.simulate_keystrokes("secondary-f");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |probe, _| probe.focused_search_count), 1);

    cx.simulate_keystrokes("/");
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |probe, _| probe.focused_search_count), 2);
}

#[test]
fn settings_control_sync_uses_parent_owned_state_snapshots() {
    let source = crate::app::app_source();
    let snapshot_sync = source
        .split_once("    fn ensure_nsh_host(")
        .and_then(|(_, tail)| tail.split_once("\n    fn handle_nsh_command("))
        .map(|(body, _)| body)
        .expect("NSH snapshot synchronization should remain inspectable");

    assert!(snapshot_sync.contains("build_settings_snapshot("));
    assert!(snapshot_sync.contains("host.bridge.push_snapshot("));
    assert!(snapshot_sync.contains("last_pushed_normalized"));
}

#[test]
fn the_tui_listener_is_a_general_setting_and_not_a_pairing_choice() {
    let general_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_general.rs");
    let page = general_ui
        .split_once("pub fn render_general_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_appearance_page("))
        .map(|(body, _)| body)
        .expect("the NSH General page should remain inspectable");
    assert!(page.contains("Vibex TUI"));
    assert!(page.contains("snap.local_clients"));
    assert!(page.contains("SettingsCommand::SetLocalClientsEnabled("));

    let source = crate::app::app_source();
    let activation = source
        .split_once("    fn activate_settings_section(")
        .and_then(|(_, tail)| tail.split_once("\n    fn request_local_clients_refresh("))
        .map(|(body, _)| body)
        .expect("section activation should remain inspectable");
    assert!(activation.contains("SettingsSection::General"));
    assert!(activation.contains("request_local_clients_refresh"));

    let refresh = source
        .split_once("    fn request_local_clients_refresh(")
        .and_then(|(_, tail)| tail.split_once("\n    fn read_local_clients("))
        .map(|(body, _)| body)
        .expect("the deferred read should remain inspectable");
    assert!(refresh.contains("cx.defer("));
    assert!(refresh.contains("read_local_clients"));

    let read = source
        .split_once("    fn read_local_clients(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_local_clients_enabled("))
        .map(|(body, _)| body)
        .expect("the reader should remain inspectable");
    assert!(read.contains("remote_connectivity_snapshot().await"));
    assert!(read.contains("LocalClientsSettingsState::Unavailable"));
}

#[test]
fn settings_dialog_keeps_navigation_outside_the_page_scroll_viewport() {
    assert_eq!(SETTINGS_DIALOG_MAX_WIDTH, 1200.0);
    assert_eq!(SETTINGS_DIALOG_MAX_HEIGHT, 900.0);

    let source = crate::app::app_source();
    let open_settings = source
        .split_once("    fn open_settings(")
        .and_then(|(_, tail)| tail.split_once("\n    fn strings("))
        .map(|(body, _)| body)
        .expect("settings dialog should remain inspectable");
    let (before_open_dialog, inside_open_dialog) = open_settings
        .split_once("window.open_dialog(cx, move |dialog, window, cx|")
        .expect("open_settings should open a dialog");
    assert!(
        !before_open_dialog.contains("window.viewport_size()"),
        "open_settings must not snapshot viewport_size before opening the dialog"
    );
    assert!(
        inside_open_dialog.contains("window.viewport_size()"),
        "open_settings must compute dialog dimensions from the live viewport inside the builder"
    );
    assert!(inside_open_dialog.contains(".centered()"));
    assert!(open_settings.contains(".entrance(gpui_component::dialog::DialogEntrance::FadeSlide)"));
    assert!(open_settings.contains(".bg(gpui::transparent_black())"));
    assert!(open_settings.contains(".h(px(dialog_height))"));
    assert!(open_settings.contains(".close_button(false)"));
    assert!(open_settings.contains(".border_0()"));
    assert!(open_settings.contains(".content(move |content, _, cx|"));
    assert!(open_settings.contains(".min_h_0()"));
    assert!(open_settings.contains(".child(settings_for_content.clone())"));
    assert!(open_settings.contains(".rounded(px(SETTINGS_DIALOG_RADIUS))"));
    assert!(!open_settings.contains("\n                .child(settings.clone())"));

    let ensure_nsh_host = source
        .split_once("    fn ensure_nsh_host(")
        .and_then(|(_, tail)| tail.split_once("\n    fn handle_nsh_command("))
        .map(|(body, _)| body)
        .expect("ensure_nsh_host should remain inspectable");
    assert!(ensure_nsh_host.contains("if self.closing_dialog && self.nsh_host.is_some()"));
    assert!(ensure_nsh_host.contains("transparent: true,"));
    assert!(ensure_nsh_host.contains("appearance: nsh_platform_gpui::Appearance::System,"));
    assert!(ensure_nsh_host.contains("view.set_appearance(nsh_appearance, cx);"));

    let settings = source
        .split_once("impl Render for FoundationSettings")
        .and_then(|(_, tail)| tail.split_once("\nfn resolve_initial_new_session_open("))
        .map(|(body, _)| body)
        .expect("settings layout should remain inspectable");
    assert!(settings.contains(".id(\"foundation-settings\")"));
    assert!(settings.contains(".key_context(\"SettingsDialog\")"));
    assert!(settings.contains("FocusSettingsSearch"));
    assert!(settings.contains("OpenConversationFind"));
    assert!(settings.contains(".overflow_hidden()"));
    assert!(settings.contains("self.ensure_nsh_host("));

    let root_ui = include_str!("../../../../../crates/vibex-settings-ui/src/lib.rs");
    assert!(root_ui.contains("fn render_wide_sidebar("));
    assert!(root_ui.contains("fn render_compact_nav("));
    assert!(root_ui.contains("SettingsCommand::CloseDialog"));
    // Sidebar owns its own scroll region, and the main page viewport scrolls independently.
    assert!(root_ui.contains(".child(nav_groups)"));
    assert!(root_ui.contains("scroll().size_full().smooth_wheel(true).child("));
}

#[gpui::test]
fn nsh_settings_mounts_app_view_and_syncs_locale_and_sections(cx: &mut TestAppContext) {
    struct LocaleResetGuard;
    impl Drop for LocaleResetGuard {
        fn drop(&mut self) {
            locale::apply_locale(LocaleMode::En);
        }
    }
    let _reset = LocaleResetGuard;

    struct SettingsHostProbe {
        _workbench: Entity<VibexWorkbench>,
        settings: Entity<FoundationSettings>,
    }

    impl Render for SettingsHostProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            v_flex()
                .w(px(1100.0))
                .h(px(760.0))
                .overflow_hidden()
                .child(self.settings.clone())
        }
    }

    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.executor().allow_parking();
    let mut probe_handle = None;
    let (_root, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        let settings = workbench.read(cx).settings_view.clone();
        let probe = cx.new(|_| SettingsHostProbe {
            _workbench: workbench,
            settings,
        });
        probe_handle = Some(probe.clone());
        Root::new(probe, window, cx)
    });
    let probe = probe_handle.expect("settings host probe should be initialized");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });

    let initial_rev = probe.read_with(cx, |probe, cx| {
        let host = probe
            .settings
            .read(cx)
            .nsh_host
            .as_ref()
            .expect("NSH Settings host should mount on first render");
        host.snapshot_revision
    });
    assert_eq!(initial_rev, 1);

    // Unrelated redraw with identical state must not push a duplicate snapshot.
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let after_noop_rev = probe.read_with(cx, |probe, cx| {
        probe
            .settings
            .read(cx)
            .nsh_host
            .as_ref()
            .expect("NSH host should stay mounted")
            .snapshot_revision
    });
    assert_eq!(
        after_noop_rev, initial_rev,
        "unrelated GPUI repaints must skip redundant NSH SettingsSnapshot pushes"
    );

    // Locale switch and activating sections update the NSH snapshot cleanly.
    probe.update_in(cx, |probe, window, cx| {
        probe.settings.update(cx, |settings, cx| {
            settings.set_locale(LocaleMode::ZhCn, window, cx);
        });
    });
    cx.run_until_parked();
    for section in [
        SettingsSection::General,
        SettingsSection::Appearance,
        SettingsSection::Session,
        SettingsSection::Archived,
        SettingsSection::Connections,
        SettingsSection::OperatorAccess,
        SettingsSection::Channels,
        SettingsSection::About,
    ] {
        probe.update_in(cx, |probe, _, cx| {
            probe.settings.update(cx, |settings, cx| {
                settings.activate_settings_section(section, cx)
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    let (final_rev, final_locale, final_section) = probe.read_with(cx, |probe, cx| {
        let host = probe
            .settings
            .read(cx)
            .nsh_host
            .as_ref()
            .expect("NSH host should remain mounted");
        let snap = host.bridge.latest_snapshot();
        (host.snapshot_revision, snap.locale, snap.active_section)
    });
    assert!(final_rev > initial_rev);
    assert_eq!(final_locale, SettingsLocale::ZhCn);
    assert_eq!(final_section, SettingsSection::About);

    probe.read_with(cx, |probe, cx| {
        if let Some(host) = probe.settings.read(cx).nsh_host.as_ref() {
            host.nsh_view.read(cx).stop();
        }
    });
    cx.run_until_parked();
}

#[gpui::test]
fn settings_dialog_resizes_and_recenters_when_window_resizes(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.executor().allow_parking();

    let mut workbench_handle = None;
    let mut window_handle = None;
    let (_root, cx) = cx.add_window_view(|window, cx| {
        window_handle = Some(window.window_handle());
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        workbench_handle = Some(workbench.clone());
        Root::new(workbench, window, cx)
    });
    let workbench = workbench_handle.expect("workbench should be initialized");
    let window_handle = window_handle.expect("window handle should be captured");

    // Start in a compact window and open Settings.
    cx.simulate_window_resize(window_handle, size(px(800.0), px(600.0)));
    cx.run_until_parked();
    workbench.update_in(cx, |wb, window, cx| {
        wb.open_settings(window, cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    // Let the dialog entrance transition settle at rest (VibexWorkbench
    // syncs reduce_motion from ui_state during initialization).
    cx.background_executor.advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let small = cx
        .debug_bounds("dialog-0")
        .expect("settings dialog should render at initial window size");
    assert!(
        f32::from(small.size.width) <= 800.0 && f32::from(small.size.height) <= 600.0,
        "initial dialog should fit inside 800x600 window: {small:?}"
    );

    // Suddenly enlarge into a tall window: dialog must grow to its max bounds
    // and remain vertically centered instead of staying frozen near the top.
    cx.simulate_window_resize(window_handle, size(px(1200.0), px(1800.0)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let enlarged = cx
        .debug_bounds("dialog-0")
        .expect("settings dialog should remain rendered after enlarging");
    assert!(
        enlarged.size.width > small.size.width,
        "settings dialog width should grow when window widens: small={small:?} enlarged={enlarged:?}"
    );
    assert!(
        enlarged.size.height > small.size.height,
        "settings dialog height should grow when window gets taller: small={small:?} enlarged={enlarged:?}"
    );
    assert!(
        (f32::from(enlarged.size.height) - SETTINGS_DIALOG_MAX_HEIGHT).abs() <= 1.0,
        "enlarged settings dialog should reach SETTINGS_DIALOG_MAX_HEIGHT: {enlarged:?}"
    );
    let expected_top = (1800.0 - f32::from(enlarged.size.height)) / 2.0;
    assert!(
        (f32::from(enlarged.origin.y) - expected_top).abs() <= 2.0,
        "enlarged settings dialog should stay vertically centered (expected top ~{expected_top}, got {enlarged:?})"
    );

    // Shrinking the window back down must shrink and re-center the dialog again.
    cx.simulate_window_resize(window_handle, size(px(640.0), px(500.0)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let shrunk = cx
        .debug_bounds("dialog-0")
        .expect("settings dialog should remain rendered after shrinking");
    assert!(
        shrunk.size.width < small.size.width && shrunk.size.height < small.size.height,
        "settings dialog should shrink when window shrinks: small={small:?} shrunk={shrunk:?}"
    );
    assert!(
        f32::from(shrunk.right()) <= 640.0 && f32::from(shrunk.bottom()) <= 500.0,
        "shrunk settings dialog should stay within the 640x500 viewport: {shrunk:?}"
    );

    workbench.read_with(cx, |wb, cx| {
        if let Some(host) = wb.settings_view.read(cx).nsh_host.as_ref() {
            host.nsh_view.read(cx).stop();
        }
    });
    cx.run_until_parked();
}

#[test]
fn legacy_gpui_kit_settings_implementation_is_removed() {
    let source = crate::app::app_source();
    for removed in [
        "fn render_general_page(",
        "fn render_appearance_page(",
        "fn render_connections_page(",
        "fn render_shortcuts_page(",
        "fn setting_row(",
        "fn settings_group(",
        "fn settings_number_stepper(",
        "fn settings_percentage_slider(",
        "struct SettingsRenderContext",
        "self.operator_access_view",
        "self.im_channels_view",
    ] {
        let found_outside_tests = source
            .split_once("#[cfg(test)]\nmod tests")
            .map(|(prod, _)| prod.contains(removed))
            .unwrap_or(false);
        assert!(
            !found_outside_tests,
            "legacy GPUI Kit Settings symbol `{removed}` must remain removed from production code"
        );
    }
    assert!(
        !std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/operator_access.rs"
        ))
        .exists(),
        "legacy operator_access.rs must remain deleted"
    );
    assert!(
        !std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/im_channels.rs")).exists(),
        "legacy im_channels.rs must remain deleted"
    );
}

/// The NSH settings sidebar keeps the search bar and nav groups aligned on
/// the same horizontal padding inside a clean mounted viewport.
#[gpui::test]
fn settings_navigation_search_matches_target_height_and_aligns_with_groups(
    cx: &mut TestAppContext,
) {
    struct NavigationLayoutProbe {
        _workbench: Entity<VibexWorkbench>,
        settings: Entity<FoundationSettings>,
    }

    impl Render for NavigationLayoutProbe {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            v_flex()
                .w(px(962.0))
                .h(px(640.0))
                .overflow_hidden()
                .child(self.settings.clone())
        }
    }

    cx.update(gpui_component::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.executor().allow_parking();
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        let settings = workbench.read(cx).settings_view.clone();
        NavigationLayoutProbe {
            _workbench: workbench,
            settings,
        }
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();

    let mounted = probe.read_with(cx, |probe, cx| probe.settings.read(cx).nsh_host.is_some());
    assert!(
        mounted,
        "NSH settings host should mount inside 962x640 viewport"
    );

    probe.read_with(cx, |probe, cx| {
        if let Some(host) = probe.settings.read(cx).nsh_host.as_ref() {
            host.nsh_view.read(cx).stop();
        }
    });
    cx.run_until_parked();

    let root_ui = include_str!("../../../../../crates/vibex-settings-ui/src/lib.rs");
    assert!(root_ui.contains(".w(px(SETTINGS_NAVIGATION_WIDTH))"));
    assert!(root_ui.contains("fn render_wide_sidebar("));
    assert!(root_ui.contains("search_candidates_for_query("));
}

/// The add flows are modals over the page, not inline sections inside it.
#[test]
fn connection_add_flows_open_over_the_page_instead_of_growing_it() {
    let connections_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_connections.rs");
    let page = connections_ui
        .split_once("pub fn render_connections_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_operator_access_section("))
        .map(|(body, _)| body)
        .expect("the NSH Connections page should remain inspectable");
    for modal in [
        "ActiveSettingsModal::ConnectionsAddSsh",
        "ActiveSettingsModal::ConnectionsBootstrapSsh",
        "ActiveSettingsModal::ConnectionsAddWsl",
        "ActiveSettingsModal::ConnectionsPairLink",
    ] {
        assert!(page.contains(modal), "the page must route {modal}");
    }

    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    for (renderer, command) in [
        (
            "fn render_connections_add_ssh_modal(",
            "SettingsCommand::ConnectionsProbeAndAddSsh",
        ),
        (
            "fn render_connections_bootstrap_ssh_modal(",
            "SettingsCommand::ConnectionsGenerateBootstrap",
        ),
        (
            "fn render_connections_add_wsl_modal(",
            "SettingsCommand::ConnectionsConnectWsl",
        ),
    ] {
        let body = modals_ui
            .split_once(renderer)
            .and_then(|(_, tail)| tail.split_once("\nfn render_"))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{renderer} should remain inspectable"));
        assert!(
            body.contains("modal_dialog("),
            "{renderer} must render inside a modal overlay"
        );
        assert!(body.contains(command), "{renderer} must dispatch {command}");
    }
}

/// Every entry point on the Connections page routes to its modal overlay.
#[test]
fn every_add_entry_point_opens_the_ssh_dialog() {
    let connections_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_connections.rs");
    let page = connections_ui
        .split_once("pub fn render_connections_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_operator_access_section("))
        .map(|(body, _)| body)
        .expect("the NSH Connections page should remain inspectable");
    for action in [
        "ActiveSettingsModal::ConnectionsAddSsh",
        "ActiveSettingsModal::ConnectionsBootstrapSsh",
        "ActiveSettingsModal::ConnectionsAddWsl",
        "SettingsCommand::ConnectionsOpenSshProgress",
    ] {
        assert!(page.contains(action), "the page must route {action}");
    }
}

/// Reading the distro list must not run on the UI thread.
#[test]
fn the_wsl_distro_read_runs_off_the_ui_thread_and_reports_every_state() {
    let source = crate::app::app_source();
    let loader = source
        .split_once("    fn load_wsl_distros(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_wsl_connection("))
        .map(|(body, _)| body)
        .expect("the WSL distro loader should remain inspectable");
    assert!(
        loader.contains("gpui_tokio::Tokio::spawn("),
        "the blocking `wsl.exe` call must not run on the foreground executor"
    );
    assert!(
        loader.contains("tokio::task::spawn_blocking("),
        "`wsl.exe` blocks, so it runs on a blocking worker"
    );
    assert!(
        loader.contains("connections_wsl_generation"),
        "a superseded read must not overwrite the newer list"
    );
    assert!(
        loader.contains("this.report_connections_failure(message, cx)"),
        "a failed read is still announced on the hint layer"
    );

    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let dialog = modals_ui
        .split_once("fn render_connections_add_wsl_modal(")
        .and_then(|(_, tail)| tail.split_once("fn render_connections_pair_link_modal("))
        .map(|(body, _)| body)
        .expect("the NSH WSL modal should remain inspectable");
    assert!(
        dialog.contains("conn.wsl_loading"),
        "the dialog says it is reading instead of claiming there are no distros"
    );
    assert!(
        dialog.contains("conn.wsl_error"),
        "the dialog keeps the failure `wsl.exe` reported"
    );
    assert!(
        dialog.contains("SettingsCommand::ConnectionsLoadWslDistros"),
        "a failed read can be retried without reopening the dialog"
    );
}

/// A WSL deployment shows its progress and lands in the instance list.
#[test]
fn a_wsl_deployment_reports_progress_and_joins_the_remote_instance_list() {
    let source = crate::app::app_source();
    assert!(source.contains("enum WslProvisioningStep"));
    assert!(source.contains("provision_with_progress"));
    assert!(source.contains("publish_wsl_provisioning_stage"));

    let start = source
        .split_once("    fn provision_wsl_distro(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Copies the latest deployment stage"))
        .map(|(body, _)| body)
        .expect("the WSL deployment should remain inspectable");
    assert!(
        start.contains("open_wsl_progress_dialog(cx)"),
        "the click that starts the deployment opens its progress"
    );
    assert!(
        start.contains("WslProvisioningSnapshot::running"),
        "the snapshot exists before the worker reports its first stage"
    );
    assert!(
        start.contains("publish_wsl_provisioning_stage"),
        "the task publishes each stage the dialog paints"
    );
    assert!(
        start.contains("provision_with_progress"),
        "the install/start/pair window reports where it is"
    );
    assert!(
        start.contains("settings.reload_connections_profiles()"),
        "a connected distro has to appear in the list immediately"
    );

    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let dialog = modals_ui
        .split_once("fn render_wsl_progress_modal(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_archived_preview_modal_live("))
        .map(|(body, _)| body)
        .expect("the NSH WSL progress modal should remain inspectable");
    assert!(
        dialog.contains("SettingsCommand::ConnectionsCloseWslProgress"),
        "the dialog can be dismissed without cancelling the deployment"
    );
    assert!(
        dialog.contains("SettingsCommand::ConnectionsRetryWslProvisioning"),
        "a failed deployment can be retried from its dialog"
    );

    let snapshot_builder = source
        .split_once("    fn build_connections_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_settings_snapshot("))
        .map(|(body, _)| body)
        .expect("the connections snapshot builder should remain inspectable");
    assert!(
        snapshot_builder.contains("self.connections_wsl_profiles"),
        "WSL profiles are listed with the SSH connections"
    );
    assert!(
        snapshot_builder.contains("ConnectionTransport::Wsl"),
        "a WSL row can render its own detail and actions"
    );
    assert!(source.contains("fn remove_wsl_connection("));
    assert!(source.contains("fn connect_wsl_connection("));
}

/// Provisioning is a closable modal, not a blocking inline section.
#[test]
fn provisioning_reports_in_a_closable_dialog() {
    let source = crate::app::app_source();
    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let ssh_progress = modals_ui
        .split_once("fn render_ssh_progress_modal(")
        .and_then(|(_, tail)| tail.split_once("fn render_wsl_progress_modal("))
        .map(|(body, _)| body)
        .expect("the NSH SSH progress modal should remain inspectable");
    assert!(
        ssh_progress.contains("SettingsCommand::ConnectionsCloseSshProgress"),
        "the dialog needs a Close of its own"
    );
    assert!(
        ssh_progress.contains("SettingsCommand::ConnectionsCancelSshProvisioning"),
        "the dialog keeps Cancel separate from Close"
    );

    let helper = source
        .split_once("    fn close_connections_progress_dialog(")
        .and_then(|(_, tail)| tail.split_once("\n    }\n"))
        .map(|(body, _)| body)
        .expect("the dismissal should remain inspectable");
    assert!(
        helper.contains("connections_progress_dismissed"),
        "the dismissal is what keeps the next progress event from reopening"
    );
    assert!(
        source.contains("connections_progress_open"),
        "progress events arrive repeatedly, so the opener must know it is open"
    );
    assert!(
        !helper.contains("cancel_ssh_provisioning"),
        "closing the dialog must not cancel the provisioning run"
    );

    // The page keeps an entry point for a running attempt, so dismissing
    // the dialog does not lose the progress.
    let connections_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_connections.rs");
    let page = connections_ui
        .split_once("pub fn render_connections_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_operator_access_section("))
        .map(|(body, _)| body)
        .expect("the NSH Connections page should remain inspectable");
    assert!(page.contains("SettingsCommand::ConnectionsOpenSshProgress"));
}

/// A probe or WSL failure outlives its dialog, as a light hint.
#[test]
fn connection_failures_are_announced_as_top_hints() {
    let source = crate::app::app_source();
    // Every failure this page can raise goes through the one helper, which
    // routes it to the workbench's notification queue.
    let report = source
        .split_once("    fn report_connections_failure(")
        .and_then(|(_, tail)| tail.split_once("\n    fn remove_ssh_connection("))
        .map(|(body, _)| body)
        .expect("the Connections failure reporter should remain inspectable");
    assert!(report.contains("SettingsOperationNotice::error(error)"));
    assert!(report.contains("notify_settings_operation"));
    for caller in [
        "    fn remove_ssh_connection(",
        "    fn probe_connections_host(",
        "    fn load_wsl_distros(",
    ] {
        let body = source
            .split_once(caller)
            .and_then(|(_, tail)| tail.split_once("\n    fn "))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{caller} should remain inspectable"));
        assert!(
            body.contains("report_connections_failure"),
            "{caller} must report through the hint layer"
        );
    }

    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let wsl_dialog = modals_ui
        .split_once("fn render_connections_add_wsl_modal(")
        .and_then(|(_, tail)| tail.split_once("fn render_connections_pair_link_modal("))
        .map(|(body, _)| body)
        .expect("the NSH WSL dialog should remain inspectable");
    assert!(
        wsl_dialog.contains("conn.wsl_check_error"),
        "a rejected port stays in the dialog that is still open"
    );
    assert!(
        wsl_dialog.contains("theme.danger"),
        "the port field's rejection is painted where it can be corrected"
    );
}

/// The browser page is where a new tab's page and the address bar's engine
/// are chosen, and both have to reach the workbench rather than only the
/// settings snapshot.
#[test]
fn the_browser_settings_page_wires_both_choices_to_the_workbench() {
    let tools_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_tools.rs");
    let page = tools_ui
        .split_once("pub fn render_browser_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_computer_page("))
        .map(|(body, _)| body)
        .expect("the NSH browser settings page should remain inspectable");
    assert!(page.contains("BrowserLinkOpenMode::EmbeddedBrowser"));
    assert!(page.contains("BrowserLinkOpenMode::SystemDefault"));
    assert!(page.contains("BrowserStartPage::Custom"));
    assert!(page.contains("BrowserSearchEngine::Custom"));
    assert!(page.contains("SettingsCommand::SetBrowserLinkOpenMode("));
    assert!(page.contains("SettingsCommand::SetBrowserStartPage("));
    assert!(page.contains("SettingsCommand::SetBrowserSearchEngine("));
    assert!(
        page.contains("SettingsCommand::SetBrowserStartPageUrl(")
            && page.contains("SettingsCommand::SetBrowserSearchEngineUrl("),
        "a custom choice needs the field its address is typed into"
    );

    let source = crate::app::app_source();
    let handler = source
        .split_once("    fn handle_nsh_command(")
        .and_then(|(_, tail)| tail.split_once("\nimpl Render for FoundationSettings"))
        .map(|(body, _)| body)
        .expect("the NSH command handler should remain inspectable");
    assert!(handler.contains("self.set_browser_link_open_mode("));
    assert!(handler.contains("self.set_browser_start_page("));
    assert!(handler.contains("self.set_browser_search_engine("));
    assert!(handler.contains("self.set_browser_start_page_url("));
    assert!(handler.contains("self.set_browser_search_engine_url("));

    assert_eq!(
        settings_section_for_query("搜索引擎"),
        Some(SettingsSection::Browser)
    );
    assert_eq!(
        settings_section_for_query("网页链接"),
        Some(SettingsSection::Browser)
    );
    let english = locale::strings(locale::ResolvedLocale::En);
    assert!(
        settings_search_candidates_for_query("start page", english)
            .iter()
            .any(|candidate| candidate.section == SettingsSection::Browser)
    );
    assert!(
        settings_search_candidates_for_query("default app", english)
            .iter()
            .any(|candidate| candidate.section == SettingsSection::Browser)
    );
}

/// Adding two hosts in a row provisions both, one after the other.
///
/// Provisioning is a single slot — one service, one snapshot, one tunnel —
/// but the add flow used to overwrite the start task, and dropping that
/// task aborted the first host's download mid-stream. The `.part` file it
/// had written stayed on disk, no error was raised, and the row read
/// "Offline / Not installed" forever. Requests queue instead, so the first
/// host finishes before the second starts and neither is lost.
#[test]
fn adding_several_hosts_queues_provisioning_instead_of_cancelling_it() {
    let source = crate::app::app_source();
    let start = source
        .split_once("    fn start_ssh_profile_provisioning(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Starts the next queued profile"))
        .map(|(body, _)| body)
        .expect("the provisioning queue entry point should remain inspectable");
    assert!(
        start.contains("ssh_provisioning_pending.push_back"),
        "a request must join the queue rather than replace the run in flight"
    );
    assert!(
        start.contains("pump_ssh_provisioning_queue"),
        "queuing a request has to hand the slot to it when it is free"
    );
    assert!(
        !start.contains("ssh_provisioning_start_task = Some("),
        "overwriting the start task is what aborted the previous download"
    );

    let pump = source
        .split_once("    fn pump_ssh_provisioning_queue(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Releases the slot"))
        .map(|(body, _)| body)
        .expect("the provisioning pump should remain inspectable");
    assert!(pump.contains("self.ssh_provisioning_starting"));
    assert!(
        pump.contains("self.ssh_provisioning.is_some()"),
        "one run owns the slot at a time"
    );
    assert!(pump.contains("pop_front"));

    let fail = source
        .split_once("    fn fail_ssh_provisioning_start(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Resolves one profile"))
        .map(|(body, _)| body)
        .expect("the failed start path should remain inspectable");
    assert!(
        fail.contains("self.ssh_provisioning_starting = false"),
        "a failed start must release the slot"
    );
    assert!(
        fail.contains("pump_ssh_provisioning_queue"),
        "one unreachable host must not park every host queued behind it"
    );
    assert!(
        fail.contains("SettingsOperationNotice::error"),
        "a start that never reaches the worker is still a visible failure"
    );

    let finish = source
        .split_once("    fn finish_ssh_provisioning(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_ssh_provisioning_outcome("))
        .map(|(body, _)| body)
        .expect("the provisioning finish path should remain inspectable");
    assert!(
        finish.contains("pump_ssh_provisioning_queue"),
        "a finished run hands the slot to the next queued host"
    );
}

/// A connection that never paired has a way back, and it is on the row.
#[test]
fn an_unpaired_connection_offers_a_working_retry() {
    let connections_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_connections.rs");
    let page = connections_ui
        .split_once("pub fn render_connections_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_operator_access_section("))
        .map(|(body, _)| body)
        .expect("the NSH Connections page should remain inspectable");
    assert!(page.contains("SettingsCommand::ConnectionsConnectOrReconnect"));
    assert!(page.contains("SettingsCommand::ConnectionsOpenEditSsh"));
    assert!(page.contains("SettingsCommand::ConnectionsResumeSshProvisioning"));

    let source = crate::app::app_source();
    let handler = source
        .split_once("SettingsCommand::ConnectionsConnectOrReconnect")
        .and_then(|(_, tail)| tail.split_once("SettingsCommand::ConnectionsRemove"))
        .map(|(body, _)| body)
        .expect("Connections action handlers should remain inspectable");
    assert!(
        handler.contains("reconnect_connection_row")
            || handler.contains("reconnect_ssh_connection"),
        "the primary button must reconnect, not only open the progress dialog"
    );

    // The workbench owns the tunnel, the registry and the live client, so
    // the real reconnect routes an unpaired profile to provisioning and a
    // paired one to the tunnel/client restore.
    let reconnect = source
        .split_once("    fn reconnect_ssh_connection(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Restores the SSH tunnel"))
        .map(|(body, _)| body)
        .expect("the reconnect path should remain inspectable");
    assert!(
        reconnect.contains("start_ssh_profile_provisioning"),
        "an unpaired profile has to be able to provision again"
    );
    assert!(
        reconnect.contains("begin_ssh_restore"),
        "a paired profile has to restore its tunnel and client"
    );

    let snapshot_builder = source
        .split_once("    fn build_connections_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn build_settings_snapshot("))
        .map(|(body, _)| body)
        .expect("the connections snapshot builder should remain inspectable");
    assert!(
        snapshot_builder.contains("profile.registered_runtime_id.is_none()"),
        "only profiles that never provisioned are offered for resume"
    );
}

/// Switching back to a parked SSH runtime reuses its live tunnel.
///
/// A parked authority keeps its `ssh -L` forward running. Spawning a second
/// forward on the same loopback port fails to bind, and adopting it then
/// drops — and kills — the healthy tunnel, so the switch found no forward
/// at all and the direct probe failed with `remote_candidates_unreachable`.
#[test]
fn switching_back_to_a_parked_ssh_runtime_reuses_its_tunnel() {
    let source = crate::app::app_source();
    let restore = source
        .split_once("    fn begin_ssh_restore(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Connects to a registered remote runtime"))
        .map(|(body, _)| body)
        .expect("the SSH restore path should remain inspectable");
    let reuse = restore
        .find("self.ssh_tunnel_reaches_profile(&profile)")
        .expect("the live tunnel must be checked before it is rebuilt");
    let teardown = restore
        .find("self.ssh_tunnel = None;")
        .expect("a stale forward must be closed before a replacement binds");
    let spawn = restore
        .find("TunnelProcess::spawn(&spawn_spec)")
        .expect("the restore still spawns a forward when it must");
    assert!(
        reuse < teardown && teardown < spawn,
        "reuse first, then close the old forward before the new one binds"
    );
}

#[test]
fn switching_away_from_remote_disconnects_client_and_resets_agent_action_lock() {
    let source = crate::app::app_source();
    let activate_local = source
        .split_once("    fn activate_local_runtime(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Clears authority-scoped UI caches"))
        .map(|(body, _)| body)
        .expect("activate_local_runtime should remain inspectable");
    assert!(
        activate_local.contains("self.disconnect_remote_client(cx)"),
        "leaving a remote authority must disconnect its WebSocket client cleanly"
    );

    let reset = source
        .split_once("    fn reset_authority_state(")
        .and_then(|(_, tail)| {
            tail.split_once(
                "\n    /// The single entry point for changing the authoritative runtime.",
            )
        })
        .map(|(body, _)| body)
        .expect("reset_authority_state should remain inspectable");
    assert!(reset.contains("self.agent_action_pending = false;"));
    assert!(reset.contains("self.agent_action_task = None;"));
    assert!(reset.contains("self.pending_initial_turn_interrupts.clear();"));
    assert!(reset.contains("self.agent_subscription_quotas.clear();"));
    assert!(reset.contains("self.agent_quota_loading.clear();"));
}

#[test]
fn dead_reused_ssh_tunnel_falls_back_to_rebuild_once() {
    let source = crate::app::app_source();
    let connect = source
        .split_once("    fn begin_remote_connect(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Reports a failed connect without moving the workbench.")
        })
        .map(|(body, _)| body)
        .expect("begin_remote_connect should remain inspectable");
    assert!(connect.contains("let fallback = this.ssh_restore_fallback.take();"));
    assert!(connect.contains("this.ssh_tunnel = None;"));
    assert!(
        connect.contains("this.begin_ssh_restore(fallback_runtime, fallback_profile, origin, cx);")
    );
}

#[test]
fn immediate_interrupt_on_new_session_unlocks_ui_without_waiting_for_send_rpc() {
    let source = crate::app::app_source();
    let submit = source
        .split_once("    fn submit_new_session(")
        .and_then(|(_, tail)| tail.split_once("\n    fn choose_runtime_selection("))
        .map(|(body, _)| body)
        .expect("submit_new_session should remain inspectable");
    assert!(submit.contains("NewSessionCreateSignal::InitialTurnInterruptSettled("));
    assert!(submit.contains("this.release_initial_turn_interrupt_lock(true);"));
    assert!(
        submit.contains("created_session_id.as_ref().unwrap_or(&pending_session_id)"),
        "pre-SessionReady failures must still clear pending_initial_turn_interrupts and the action lock"
    );
}

/// A parked connection stops reading "Connected".
///
/// The settings row used to paint success whenever `last_connected_at_ms`
/// was set, which is history: it stayed green while the workbench was
/// parked on the embedded runtime. Liveness is now the workbench's mirror.
#[test]
fn a_parked_connection_stops_reading_connected() {
    let source = crate::app::app_source();
    let status = source
        .split_once("    fn connection_row_status(")
        .and_then(|(_, tail)| tail.split_once("\n    fn request_ssh_log("))
        .map(|(body, _)| body)
        .expect("the live connection status should remain inspectable");
    assert!(
        status.contains("connections_live_status"),
        "the page must use the workbench's live mirror"
    );
    assert!(
        !status.contains("last_connected_at_ms"),
        "a stored last-connected timestamp is not liveness"
    );

    let mirror = source
        .split_once("    fn sync_connections_live_status(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sync_ssh_provisioning_settings("))
        .map(|(body, _)| body)
        .expect("the live mirror should remain inspectable");
    assert!(
        mirror.contains("runtime_registry.active_runtime_id()"),
        "a profile parked behind another authority is Offline"
    );
    assert!(
        mirror.contains("remote_client"),
        "the live client is what makes a profile Connected"
    );
}

/// An SSH connection's own name labels the runtime it produced.
///
/// Every remote machine can publish the same "dev", so a row built only
/// from the runtime's name was indistinguishable from the embedded one.
/// The SSH connection's name fills an unnamed runtime row, while an
/// explicit runtime rename still wins.
#[test]
fn an_ssh_connection_name_labels_its_runtime_row() {
    let source = crate::app::app_source();
    let sync = source
        .split_once("    fn sync_ssh_profile_display_name(")
        .and_then(|(_, tail)| tail.split_once("\n    fn sync_connections_live_status("))
        .map(|(body, _)| body)
        .expect("the display-name sync should remain inspectable");
    assert!(
        sync.contains("profile.registered_runtime_id"),
        "the name comes from the profile bound to the runtime"
    );
    assert!(
        sync.contains("runtime.display_name.is_none()"),
        "an explicit runtime rename must win over the connection name"
    );
    assert!(
        source.contains("self.sync_ssh_profile_display_name(&runtime_id, cx);"),
        "both the first provisioning and a reconnect label the row"
    );
}

/// A debug or unsigned preview build may install a locally built server
/// tarball.
///
/// Every provisioning path used to go straight to the signed release
/// manifest, which only a signed release build can verify: `dev:desktop`
/// and a locally built preview package carry no `VIBEX_UPDATE_PUBLIC_KEY`,
/// so adding an SSH host or a WSL distro answered
/// `app_update_verification_key_unavailable` and the feature could not be
/// exercised while developing or testing preview builds. Each path now asks
/// the local override first and falls back to the manifest, and RC, Stable,
/// and signed builds compile the override out.
#[test]
fn a_development_build_resolves_the_server_artifact_before_the_manifest() {
    let source = crate::app::app_source();
    for (start, end) in [
        (
            "    fn resolve_ssh_profile_provisioning(",
            "\n    /// Makes the preparing window visible",
        ),
        (
            "    fn start_ssh_runtime_upgrade(",
            "\n    fn update_profile_runtime_version(",
        ),
        (
            "    fn provision_wsl_distro(",
            "\n    fn sync_wsl_provisioning_settings(",
        ),
    ] {
        let body = source
            .split_once(start)
            .and_then(|(_, tail)| tail.split_once(end))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{start} should remain inspectable"));
        let development = body
            .find("development_server_artifact(")
            .unwrap_or_else(|| panic!("{start} must consult the development override"));
        let release = body
            .find("release_server_artifact(")
            .unwrap_or_else(|| panic!("{start} must keep the signed release path"));
        assert!(
            development < release,
            "{start} must try the local artifact before the signed manifest"
        );
    }

    let helper = source
        .split_once("fn development_server_artifact(")
        .and_then(|(_, tail)| tail.split_once("\n/// Where one stage of a release artifact"))
        .map(|(body, _)| body)
        .expect("the development override should remain inspectable");
    assert!(
        helper.contains("dev_artifact::from_environment"),
        "the override reads the one module that owns the environment names"
    );

    // RC, Stable, and signed release builds must compile the override out.
    let module = include_str!("../../ssh_connection/dev_artifact.rs");
    assert!(module.contains("const ALLOW_LOCAL_ARTIFACT_OVERRIDE: bool"));
    assert!(module.contains("option_env!(\"VIBEX_CHANNEL\")"));
    assert!(
        module.contains("option_env!(\"VIBEX_UPDATE_PUBLIC_KEY\")"),
        "a signed desktop has to answer None, never a local file"
    );
    assert!(
        module.contains("if !ALLOW_LOCAL_ARTIFACT_OVERRIDE {"),
        "RC, Stable, and signed release builds must compile the override out"
    );
    assert!(
        source.contains("release_server_artifact("),
        "the signed manifest stays the release authority"
    );
}

/// The progress dialog appears on the click, not after the download.
///
/// A deployment begins with the SSH probe, the signed manifest and a ~38 MB
/// artifact, all before the coordinator exists. The dialog used to render
/// only coordinator snapshots, so an add showed nothing for minutes and
/// then jumped straight into the middle of the run. The start task now
/// publishes a placeholder at the first step, which is what this pins.
#[test]
fn the_progress_dialog_appears_before_the_artifact_download_finishes() {
    let source = crate::app::app_source();
    let resolve = source
        .split_once("    fn resolve_ssh_profile_provisioning(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Makes the preparing window visible"))
        .map(|(body, _)| body)
        .expect("the start path should remain inspectable");
    let placeholder = resolve
        .find("begin_ssh_provisioning_preparing(")
        .expect("the start must publish a placeholder before it downloads");
    let download = resolve
        .find("release_server_artifact(")
        .expect("the start still resolves the artifact through the signed release");
    assert!(
        placeholder < download,
        "the dialog has to be claimed before the download, not after it"
    );
    assert!(
        resolve.contains("PreparingStage::new("),
        "each stage must be published so the detail line follows the work"
    );

    let preparing = source
        .split_once("    fn begin_ssh_provisioning_preparing(")
        .and_then(|(_, tail)| tail.split_once("\n    fn poll_ssh_provisioning_preparing("))
        .map(|(body, _)| body)
        .expect("the preparing window should remain inspectable");
    assert!(preparing.contains("ProvisioningSnapshot::preparing("));
    assert!(preparing.contains("PREPARING_ATTEMPT_ID"));
    assert!(
        preparing.contains("sync_ssh_provisioning_settings(cx)"),
        "the settings page owns the dialog; the placeholder has to reach it"
    );

    // The service's first real snapshot replaces the placeholder instead of
    // blanking the dialog for the frames in between.
    let start = source
        .split_once("    fn start_ssh_provisioning(")
        .and_then(|(_, tail)| tail.split_once("\n    fn bind_ssh_profile_runtime("))
        .map(|(body, _)| body)
        .expect("the provisioning start path should remain inspectable");
    assert!(
        start.contains("PREPARING_ATTEMPT_ID"),
        "the handoff must keep the placeholder on screen until the worker reports"
    );

    // Closing the dialog during the download must survive the handoff: the
    // placeholder and the service's first snapshot are one run to the
    // reader, so a dismissal keyed only to the placeholder id would let the
    // dialog reopen by itself at step one.
    let sync = source
        .split_once("    fn sync_ssh_provisioning_settings(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_ssh_provisioning("))
        .map(|(body, _)| body)
        .expect("the settings sync should remain inspectable");
    assert!(
        sync.contains("connections_progress_dismissed = Some((profile_id.clone(), attempt_id))"),
        "a dismissed placeholder has to suppress the run it became"
    );
}

/// A paired SSH runtime reaches the panel it was added from.
///
/// Pairing writes the registry from the provisioning worker thread, so the
/// workbench's copy — read once at boot — never learned about the new
/// runtime. The row was missing from Remote instances with nothing to
/// switch to, and `mark_runtime_active` then named an id the registry did
/// not hold, which `validate` rejects and the save fails as a whole.
#[test]
fn a_newly_paired_ssh_runtime_reaches_the_remote_instance_list() {
    let source = crate::app::app_source();
    let install = source
        .split_once("    fn install_remote_client(")
        .and_then(|(_, tail)| tail.split_once("\n    fn park_local_runtime("))
        .map(|(body, _)| body)
        .expect("the remote install path should remain inspectable");
    let reload = install
        .find("self.runtime_registry = store.load_or_migrate();")
        .expect("the install path must reload the registry the pairing wrote");
    let activate = install
        .find("self.mark_runtime_active(&runtime_id, cx);")
        .unwrap_or_else(|| panic!("the install path must still activate the runtime"));
    assert!(
        reload < activate,
        "the registry has to contain the runtime before it becomes active"
    );
    assert!(
        install.contains("upsert(client.credential.clone()"),
        "a pairing that never reached the store still needs a row"
    );
}

#[test]
fn persisted_state_restore_guards_against_stale_boot_and_attached_workspace() {
    let source = crate::app::app_source();

    let install_remote = source
        .split_once("    fn install_remote_client(")
        .and_then(|(_, tail)| tail.split_once("\n    fn refresh_runtime_compatibility("))
        .map(|(body, _)| body)
        .expect("install_remote_client should remain inspectable");
    assert!(
        install_remote.contains("self.bump_boot_generation();"),
        "switching to a remote runtime must invalidate any in-flight local boot task"
    );
    assert!(
        install_remote.contains("self.boot_task = None;"),
        "switching to a remote runtime must cancel any in-flight local boot task"
    );

    let boot_local = source
        .split_once("    fn boot_local_runtime(")
        .and_then(|(_, tail)| tail.split_once("\n    fn log_desktop_startup_stage_end("))
        .map(|(body, _)| body)
        .expect("boot_local_runtime should remain inspectable");
    let guard = boot_local
        .find("if this.boot_generation != boot_generation")
        .expect("boot_local_runtime must reject superseded completions");
    let apply = boot_local
        .find("this.apply_loaded_ui_state(state, cx);")
        .expect("boot_local_runtime must apply loaded UI state");
    assert!(
        guard < apply,
        "boot_local_runtime must check boot_generation before restoring persisted UI state"
    );

    let attach_local = source
        .split_once("    fn attach_to_local_home_owner(")
        .and_then(|(_, tail)| tail.split_once("\n    fn install_local_attached_runtime("))
        .map(|(body, _)| body)
        .expect("attach_to_local_home_owner should remain inspectable");
    let attach_guard = attach_local
        .find("if this.boot_generation != boot_generation")
        .expect("attach_to_local_home_owner must reject superseded completions");
    let detach = attach_local.find("this.park_local_runtime(cx);").expect(
        "attach_to_local_home_owner must detach any active workspace before restoring state",
    );
    let attach_apply = attach_local
        .find("this.apply_loaded_ui_state(state, cx);")
        .expect("attach_to_local_home_owner must apply loaded UI state");
    assert!(
        attach_guard < detach && detach < attach_apply,
        "attach_to_local_home_owner must check boot_generation and detach the active workspace before restoring persisted UI state"
    );
}

/// A session read must never be answered by the parked embedded runtime.
///
/// Switching to a paired authority parks the embedded runtime instead of
/// shutting it down, so `self.runtime` stays `Some` for the whole remote
/// session. Every Agent read that keyed off that field therefore asked the
/// parked runtime about a session only the remote authority owns, and the
/// answer was `session_not_found` on a page whose timeline had already
/// loaded. `local_authority` is the one place that decides, and the session
/// paths have to go through it.
#[test]
fn a_parked_runtime_never_answers_for_a_remote_session() {
    let source = crate::app::app_source();
    let helper = source
        .split_once("    fn local_authority(&self)")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Makes the embedded runtime authoritative again")
        })
        .map(|(body, _)| body)
        .expect("the authority selector should remain inspectable");
    assert!(helper.contains("if self.remote_client.is_some() {"));
    assert!(helper.contains("return None;"));
    assert!(helper.contains("self.runtime.clone()"));

    // The reads and writes that belong to the authority on screen. A path
    // that reads `self.runtime` directly answers from the parked runtime.
    for (name, opener, closer) in [
        (
            "session selection",
            "    fn select_session_with_history(",
            "\n    /// Remote twin of [`Self::load_agent_session_timeline`]",
        ),
        (
            "older history",
            "    fn load_older_agent_timeline(",
            "\n    /// Merges an older page into the borrowed view.",
        ),
        (
            "timeline detail",
            "    fn request_timeline_detail(",
            "\n    /// Installs the full payload an activity read produced.",
        ),
        (
            "timeline refetch",
            "    fn refresh_selected_agent_timeline(",
            "\n    fn load_agent_session_projection(",
        ),
        (
            "token usage",
            "    fn refresh_agent_token_usage(",
            "\n    /// Reads the live token snapshot from the paired runtime.",
        ),
        (
            "composer dispatch",
            "    fn dispatch_admitted_composer_message(",
            "\n    /// Probes the latest turn outcome when the composer queue is waiting on an",
        ),
        (
            "fork",
            "    fn fork_session_at(",
            "\n    #[allow(clippy::too_many_arguments)]\n    fn begin_inline_user_message_edit(",
        ),
    ] {
        let body = source
            .split_once(opener)
            .and_then(|(_, tail)| tail.split_once(closer))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("{name} should remain inspectable"));
        assert!(
            body.contains("self.local_authority()"),
            "{name} must read the authority on screen, not the parked runtime"
        );
        assert!(
            !body.contains("self.runtime.clone()"),
            "{name} must not reach for the parked runtime directly"
        );
    }
}

#[test]
fn ssh_provisioning_worker_is_wired_into_the_workbench() {
    let source = crate::app::app_source();
    let start = source
        .split_once("    fn start_ssh_provisioning(")
        .and_then(|(_, tail)| tail.split_once("\n    fn finish_ssh_provisioning("))
        .map(|(body, _)| body)
        .expect("the SSH provisioning start path should remain inspectable");
    assert!(start.contains("ProvisioningService::start"));
    assert!(
        start.contains("gpui_tokio::Tokio::handle(cx)") && start.contains("&runtime,"),
        "the run must borrow the workbench runtime; a runtime of the \
         worker's own dies with the worker and breaks the installed \
         backend's socket"
    );
    assert!(start.contains("ProvisioningServiceEvent::Update"));
    assert!(start.contains("ProvisioningServiceEvent::Finished"));
    let finish = source
        .split_once("    fn finish_ssh_provisioning(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Attaches the workbench to a remote runtime")
        })
        .map(|(body, _)| body)
        .expect("the SSH provisioning finish path should remain inspectable");
    assert!(finish.contains("install_remote_client"));
    assert!(finish.contains("mark_runtime_active"));
    assert!(finish.contains("take_tunnel_process"));
    assert!(source.contains("ssh_tunnel: Option<TunnelProcess>"));
    assert!(source.contains("registered_runtime_id"));
    assert!(source.contains("fn begin_ssh_restore("));
    assert!(source.contains("fn ssh_profile_for_runtime("));
    assert!(source.contains("supervisor::ensure_started"));
    assert!(source.contains("TunnelProcess::spawn"));
    assert!(source.contains("fn adopt_ssh_tunnel("));
    assert!(source.contains("ssh_tunnel_generation"));
    assert!(source.contains("SSH tunnel restarted"));
    assert!(source.contains("fn start_ssh_runtime_upgrade("));
    assert!(source.contains("upgrade_runtime("));
    assert!(source.contains("reconnect_after_ssh_upgrade"));
    assert!(source.contains("channel_for_version_str"));
    assert!(source.contains("fn ssh_runtime_compatibility("));
    assert!(source.contains("compat::evaluate"));
    assert!(source.contains("runtime_compatibility"));
    let runtime_manager_ui =
        include_str!("../../../../../crates/vibex-topbar-ui/src/runtime_manager.rs");
    let connections_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_connections.rs");
    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    assert!(runtime_manager_ui.contains("detail.show_update_runtime"));
    assert!(runtime_manager_ui.contains("DetailInlineMode::Upgrade"));
    assert!(runtime_manager_ui.contains("RuntimeManagerCommand::ConfirmUpgradeSsh("));
    assert!(connections_ui.contains("SettingsCommand::ConnectionsUpdateSshRuntime("));
    assert!(source.contains("RuntimeManagerCommand::ConfirmUpgradeSsh(runtime_id) =>"));
    assert!(source.contains("self.start_ssh_runtime_upgrade(profile.id, cx)"));
    assert!(source.contains("wb.start_ssh_runtime_upgrade(profile_id, cx)"));
    assert!(runtime_manager_ui.contains("RuntimeManagerCommand::SetSshUpgradePolicy"));
    assert!(source.contains("RuntimeManagerCommand::SetSshUpgradePolicy"));
    assert!(source.contains("SshUpgradePolicy::Notify"));
    assert!(runtime_manager_ui.contains("RuntimeManagerCommand::SetMacosLifecycle"));
    assert!(source.contains("RuntimeManagerCommand::SetMacosLifecycle"));
    assert!(source.contains("SshMacOsLifecycle::LaunchAgent"));
    assert!(modals_ui.contains("prov.diagnostic_summary"));
    assert!(modals_ui.contains("prov.diagnostic_log_command"));
    assert!(modals_ui.contains("prov.log_copy_text"));
    assert!(modals_ui.contains("SettingsCommand::ConnectionsRequestSshLog("));
    assert!(connections_ui.contains("SettingsCommand::ConnectionsRequestSshLog("));
    assert!(source.contains("fn request_ssh_log("));
    assert!(source.contains("connection_diagnostic_title"));
    assert!(source.contains("remote_os"));
    assert!(source.contains("diagnose_with_platform"));
    assert!(source.contains("fn uninstall_ssh_runtime("));
    assert!(source.contains("fn remove_ssh_profile_for_runtime("));
    assert!(runtime_manager_ui.contains("detail.can_uninstall_ssh"));
    assert!(runtime_manager_ui.contains("RuntimeManagerCommand::ConfirmUninstallSsh"));
    assert!(source.contains("RuntimeManagerCommand::ConfirmUninstallSsh"));
    assert!(modals_ui.contains("SettingsCommand::ConnectionsUninstallSshRuntime"));
    assert!(connections_ui.contains("ActiveSettingsModal::ConnectionsAddWsl"));
    assert!(connections_ui.contains("ActiveSettingsModal::ConnectionsBootstrapSsh"));
    assert!(modals_ui.contains("SettingsCommand::ConnectionsGenerateBootstrap"));
    assert!(modals_ui.contains("SettingsCommand::ConnectionsConnectWsl"));
    assert!(source.contains("SettingsCommand::ConnectionsConnectWsl"));
    assert!(runtime_manager_ui.contains("RuntimeManagerCommand::EditSshProfile("));
    assert!(connections_ui.contains("SettingsCommand::ConnectionsOpenEditSsh("));
    assert!(source.contains("RuntimeManagerCommand::EditSshProfile(runtime_id) =>"));
    assert!(source.contains("runtime-edit-save"));
}

#[test]
fn connections_section_is_discoverable_and_uses_the_profile_store() {
    assert_eq!(
        settings_section_for_query("ssh"),
        Some(SettingsSection::Connections)
    );
    assert_eq!(
        settings_section_label(SettingsSection::Connections),
        locale::text("Remote instances", "远程实例", "遠端執行個體")
    );
    let english = locale::strings(locale::ResolvedLocale::En);
    assert!(
        settings_search_candidates_for_query("ssh", english)
            .iter()
            .any(|candidate| candidate.section == SettingsSection::Connections)
    );
    let source = crate::app::app_source();
    let connections_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_connections.rs");
    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    assert!(source.contains("connections_profiles: Vec<SshConnectionProfile>"));
    assert!(source.contains("SshProfileStore::at_home"));
    assert!(source.contains("fn load_connections_discovery("));
    assert!(source.contains("fn probe_connections_host("));
    assert!(source.contains("start_ssh_profile_provisioning"));
    assert!(source.contains("latest_verified_manifest"));
    assert!(source.contains("download_server_artifact"));
    assert!(source.contains("cancel_ssh_provisioning"));
    assert!(modals_ui.contains("render_ssh_progress_modal"));
    assert!(modals_ui.contains("SettingsCommand::ConnectionsCancelSshProvisioning"));
    assert!(modals_ui.contains("SettingsCommand::ConnectionsRetrySshProvisioning"));
    assert!(modals_ui.contains("conn.discovered_hosts"));
    let id = connections_profile_id("dev@host.example", 42);
    assert!(id.len() <= 64);
    assert!(
        id.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
        })
    );
    assert!(id.ends_with("-42"));
    for status in [
        "ConnectionRowStatus::Connected",
        "ConnectionRowStatus::Offline",
        "ConnectionRowStatus::NeedsAttention",
        "ConnectionRowStatus::Connecting",
    ] {
        assert!(
            connections_ui.contains(status),
            "{status} should be mapped in NSH Connections UI"
        );
    }
}

#[test]
fn remote_instances_are_reachable_from_every_settings_entry_point() {
    let source = crate::app::app_source();
    let section = |start: &str, end: &str| {
        source
            .split_once(start)
            .and_then(|(_, tail)| tail.split_once(end))
            .map(|(body, _)| body.to_string())
            .unwrap_or_else(|| panic!("{start} should remain inspectable"))
    };
    // The remote instances surface is no longer behind a release flag: the
    // NSH navigation, search, and command palette all list it unconditionally.
    let bridge_src = include_str!("../../../../../crates/vibex-settings-ui/src/bridge.rs");
    assert!(bridge_src.contains("SettingsSection::Connections"));
    let root_src = include_str!("../../../../../crates/vibex-settings-ui/src/lib.rs");
    assert!(root_src.contains("fn render_wide_sidebar("));
    assert!(!root_src.contains("connections_visible"));
    let search_src = include_str!("../../../../../crates/vibex-settings-ui/src/search.rs");
    assert!(search_src.contains("section: SettingsSection::Connections"));
    assert!(!search_src.contains("connections_visible"));
    let palette = section("    fn command_palette_sections(", "\n    }\n");
    assert!(palette.contains("settings_search_candidates_for_query(query, strings)"));
    assert!(!palette.contains("SettingsSection::Connections"));
    // Runtime authority: an SSH or WSL runtime boots and switches like any
    // other remote runtime.
    let boot = section("    fn boot_remote_runtime(", "\n    }\n");
    assert!(!boot.contains("ssh_remote_runtime_enabled"));
    let switch = section(
        "    fn switch_to_runtime(",
        "\n    /// Records which runtime",
    );
    assert!(!switch.contains("ssh_remote_runtime_enabled"));
    assert!(
        switch.contains("self.begin_ssh_restore("),
        "switching should still restore SSH runtimes"
    );
    // The Developer page no longer carries the flag's switch.
    let system_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs");
    let developer = system_ui
        .split_once("pub fn render_developer_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_about_section("))
        .map(|(body, _)| body)
        .expect("the NSH Developer page should remain inspectable");
    assert!(!developer.contains("feature::env_override()"));
    assert!(!developer.contains("set_ssh_remote_runtime"));
    // Nothing in the app still reaches for the retired release flag; the
    // literal pieces are split so this assertion cannot match itself.
    assert!(!source.contains(concat!("ssh_connection::", "feature")));
    assert!(!source.contains(concat!("VIBEX_SSH_REMOTE", "_RUNTIME")));
    assert!(!source.contains(concat!("developer.ssh_remote", "_runtime")));
}

/// Settings reads the runtime registry from disk, so removal has to write
/// it before asking the page to reload.
///
/// Reloading first re-read the file that still contained the runtime and
/// painted the removed row back; the actual file write happened after the
/// repaint, so the row only disappeared when the page was reopened. A
/// directly paired runtime shows this most clearly because it has no
/// profile store whose removal would independently hide its row.
#[test]
fn removing_a_runtime_persists_before_the_connections_page_reloads() {
    let source = crate::app::app_source();
    let body = source
        .split_once("    fn remove_runtime(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Deletes the runtime side of a removed SSH connection")
        })
        .map(|(body, _)| body)
        .expect("the runtime removal should remain inspectable");
    let persist = body
        .find("self.persist_runtime_registry(cx);")
        .expect("removal must persist the registry");
    let reload = body
        .find("settings.reload_connections_profiles();")
        .expect("removal must refresh the Connections page");
    assert!(
        persist < reload,
        "the registry must be on disk before the page re-reads it"
    );
    assert!(
        body.contains("self.activate_local_runtime(cx);"),
        "removing the active runtime still returns to the embedded authority"
    );
}

/// A pairing link and a bare code are two shapes of the same entry.
///
/// The dialog decides from the text itself whether the address field is
/// needed, and the claim path picks the matching transport. A regression
/// that made a link require an address, or sent a bare code to the link
/// parser, would strand exactly the connection string this page restores.
#[test]
fn pairing_entries_are_classified_by_shape() {
    let carries = |entry: &str| PairingEntryKind::classify(entry).carries_address();
    assert!(carries("vibex://pair#/code/abc"));
    assert!(carries("  #/code/abc  "));
    assert!(
        carries("vibex://open/tailnet#/pair/offer"),
        "another desktop's offer carries its own address"
    );
    assert!(!carries("123-456-789"));
    assert!(!carries("https://192.168.1.10:8765"));
    assert!(!carries(""));

    assert!(
        pairing_entry_error_copy("remote_pairing_code_invalid").is_some(),
        "a wrong code has recovery copy"
    );
    assert!(
        pairing_entry_error_copy("remote_pairing_link_invalid").is_some(),
        "a malformed link has recovery copy"
    );
    for code in [
        "remote_pairing_offer_expired",
        "remote_pairing_offer_already_claimed",
        "remote_pairing_offer_canceled",
        "remote_pairing_relay_routing_invalid",
        "remote_pairing_entry_route_mismatch",
    ] {
        assert!(
            pairing_entry_error_copy(code).is_some(),
            "{code} has recovery copy"
        );
    }
    assert!(pairing_entry_error_copy("remote_something_else").is_none());

    let connections_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_connections.rs");
    let page = connections_ui
        .split_once("pub fn render_connections_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_operator_access_section("))
        .map(|(body, _)| body)
        .expect("the NSH Connections page should remain inspectable");
    assert!(
        page.contains("ActiveSettingsModal::ConnectionsPairLink"),
        "the page must route the pairing-link entry"
    );
    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let dialog = modals_ui
        .split_once("fn render_connections_pair_link_modal(")
        .and_then(|(_, tail)| tail.split_once("fn render_connections_uninstall_modal("))
        .map(|(body, _)| body)
        .expect("the NSH pairing modal should remain inspectable");
    assert!(dialog.contains("signals.conn_pair_entry"));
    assert!(dialog.contains("signals.conn_pair_server"));
    assert!(dialog.contains("snap.connections.pairing_error"));
    assert!(dialog.contains("SettingsCommand::ConnectionsSubmitPairing"));

    let source = crate::app::app_source();
    let claim = source
        .split_once("    fn begin_pairing_entry_connect(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Completes a successful pairing claim"))
        .map(|(body, _)| body)
        .expect("the pairing claim should remain inspectable");
    assert!(claim.contains("claim_server_pairing_link"));
    assert!(claim.contains("claim_desktop_pairing_offer"));
    assert!(claim.contains("claim_server_pairing_code"));
    assert!(claim.contains("DesktopRuntimeRegistryStore"));
    let success = source
        .split_once("    fn finish_pairing_entry_success(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Puts a failed pairing"))
        .map(|(body, _)| body)
        .expect("the pairing success path should remain inspectable");
    assert!(success.contains("begin_remote_connect"));
    assert!(success.contains("reload_connections_profiles"));
}

/// The WSL port is chosen before the deployment and checked before the
/// download.
///
/// The issue this covers is a busy `8765` that made adding a distro fail
/// with no way to pick another port. The range is validated locally, the
/// occupancy is probed through `wsl.exe`, and a conflict keeps the dialog
/// open on the port field instead of closing into a progress dialog that
/// cannot change it.
#[test]
fn a_wsl_runtime_port_is_bounded_and_preflighted() {
    assert_eq!(parse_wsl_runtime_port("8765"), Ok(8765));
    assert_eq!(parse_wsl_runtime_port(" 18765 "), Ok(18765));
    for invalid in ["", "0", "80", "1023", "65536", "abc", "-1"] {
        assert!(
            parse_wsl_runtime_port(invalid).is_err(),
            "{invalid:?} must be rejected"
        );
    }

    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let dialog = modals_ui
        .split_once("fn render_connections_add_wsl_modal(")
        .and_then(|(_, tail)| tail.split_once("fn render_connections_pair_link_modal("))
        .map(|(body, _)| body)
        .expect("the NSH WSL modal should remain inspectable");
    assert!(
        dialog.contains("signals.conn_wsl_port"),
        "the dialog carries the port field"
    );
    assert!(
        dialog.contains("conn.wsl_check_error"),
        "a rejected port is shown where it can be corrected"
    );
    assert!(dialog.contains("SettingsCommand::ConnectionsConnectWsl"));

    let source = crate::app::app_source();
    let check = source
        .split_once("    fn check_wsl_runtime_port(")
        .and_then(|(_, tail)| tail.split_once("\n    fn provision_wsl_distro("))
        .map(|(body, _)| body)
        .expect("the port preflight should remain inspectable");
    assert!(check.contains("tokio::task::spawn_blocking("));
    assert!(check.contains("probe_environment"));
    assert!(
        check.contains("wsl_port_busy"),
        "a busy port is distinguished from a generic probe failure"
    );
    assert!(
        check.contains("this.provision_wsl_distro(distro, port, cx)"),
        "the checked port is the one the deployment uses"
    );
    let start = source
        .split_once("    fn provision_wsl_distro(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Copies the latest deployment stage"))
        .map(|(body, _)| body)
        .expect("the WSL deployment should remain inspectable");
    assert!(start.contains("WslProvisioner::new("));
    assert!(
        !start.contains("8765"),
        "the deployment must not fall back to the fixed port"
    );
    assert!(start.contains("remote_port: port"));
}

#[test]
fn bootstrap_command_authorizes_the_account_the_user_names() {
    let source = crate::app::app_source();
    let generate = source
        .split_once("    fn generate_bootstrap_command(")
        .and_then(|(_, tail)| tail.split_once("\n    }\n"))
        .map(|(body, _)| body)
        .expect("bootstrap generation should remain inspectable");
    assert!(generate.contains("let user = user.trim().to_string();"));
    assert!(generate.contains("bootstrap::generate(&user,"));
    assert!(!generate.contains("generate(\"ubuntu\""));
    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    assert!(modals_ui.contains("SettingsCommand::ConnectionsGenerateBootstrap"));
}

#[test]
fn runtime_detail_routes_desktop_updates_and_explains_mac_sleep() {
    let source = crate::app::app_source();
    let detail = source
        .split_once("    fn build_runtime_detail_snapshot(")
        .and_then(|(_, tail)| tail.split_once("\n    fn ensure_runtime_manager_nsh("))
        .map(|(body, _)| body)
        .expect("the runtime detail snapshot should remain inspectable");
    assert!(detail.contains("RuntimeCompatibility::DesktopUpdateRequired"));
    assert!(detail.contains("show_update_vibex"));
    let handler = source
        .split_once("    fn handle_runtime_manager_command(")
        .and_then(|(_, tail)| tail.split_once("\n    fn set_ssh_upgrade_policy("))
        .map(|(body, _)| body)
        .expect("the runtime manager command handler should remain inspectable");
    assert!(handler.contains("RuntimeManagerCommand::OpenUpdateVibex"));
    assert!(handler.contains("open_settings_section(SettingsSection::About"));
    let topbar_runtime =
        include_str!("../../../../../crates/vibex-topbar-ui/src/runtime_manager.rs");
    assert!(topbar_runtime.contains("caffeinate -i"));
}

#[test]
fn format_transfer_progress_formats_bytes_kb_mb_and_percentages() {
    assert_eq!(format_transfer_progress(512, 1024), "512 B / 1 KB (50%)");
    assert_eq!(
        format_transfer_progress(512 * 1024, 1024 * 1024),
        "512 KB / 1.0 MB (50%)"
    );
    assert_eq!(
        format_transfer_progress(12 * 1024 * 1024, 48 * 1024 * 1024),
        "12.0 MB / 48.0 MB (25%)"
    );
    assert_eq!(
        format_transfer_progress(60 * 1024 * 1024, 48 * 1024 * 1024),
        "48.0 MB / 48.0 MB (100%)"
    );
    assert_eq!(format_transfer_progress(2048, 0), "2 KB");
}

#[test]
fn parse_manual_ssh_target_handles_hosts_users_ports_and_ipv6() {
    assert_eq!(
        parse_manual_ssh_target("alice@dev.example.com:2222"),
        Ok(ParsedManualSshTarget {
            host: "dev.example.com".to_string(),
            user: Some("alice".to_string()),
            port: Some(2222),
        })
    );
    assert_eq!(
        parse_manual_ssh_target("  alice@10.0.0.5  "),
        Ok(ParsedManualSshTarget {
            host: "10.0.0.5".to_string(),
            user: Some("alice".to_string()),
            port: None,
        })
    );
    assert_eq!(
        parse_manual_ssh_target("box.local:2200"),
        Ok(ParsedManualSshTarget {
            host: "box.local".to_string(),
            user: None,
            port: Some(2200),
        })
    );
    assert_eq!(
        parse_manual_ssh_target("alice@[::1]:2222"),
        Ok(ParsedManualSshTarget {
            host: "[::1]".to_string(),
            user: Some("alice".to_string()),
            port: Some(2222),
        })
    );
    assert_eq!(
        parse_manual_ssh_target("::1"),
        Ok(ParsedManualSshTarget {
            host: "[::1]".to_string(),
            user: None,
            port: None,
        })
    );
    for invalid in [
        "",
        "   ",
        "alice@host name",
        "@example.com",
        "alice@",
        "a@b@c",
        "example.com:0",
        "example.com:99999",
        "-oProxyCommand=bad",
        "example.com;rm -rf /",
        "[::1",
    ] {
        assert!(
            parse_manual_ssh_target(invalid).is_err(),
            "expected {invalid:?} to be rejected"
        );
    }
}

#[test]
fn connections_page_keeps_the_empty_and_stacked_list_scaffolding() {
    let source = crate::app::app_source();
    // The retired inline section flag is gone from the whole file, so a
    // later change cannot reintroduce the layout shift by reviving it.
    assert!(!source.contains(concat!("connections_add_", "preview")));

    let connections_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_connections.rs");
    let page = connections_ui
        .split_once("pub fn render_connections_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_operator_access_section("))
        .map(|(body, _)| body)
        .expect("the NSH Connections page should remain inspectable");
    assert!(page.contains("ActiveSettingsModal::ConnectionsAddSsh"));
    assert!(page.contains("ActiveSettingsModal::ConnectionsBootstrapSsh"));
    assert!(page.contains("ActiveSettingsModal::ConnectionsAddWsl"));
    assert!(page.contains("ActiveSettingsModal::ConnectionsPairLink"));
    assert!(page.contains("if conn.rows.is_empty()"));
    assert!(page.contains("icons::more_horizontal()"));
    assert!(page.contains("theme.fg_muted"));
}

/// A saved connection can be deleted from its own row.
///
/// Removal asks first, deletes the profile from the store, and hands the
/// runtime teardown back to the workbench that owns the tunnel and the
/// provisioning run.
#[test]
fn connection_rows_can_remove_a_profile_that_never_paired() {
    let connections_ui =
        include_str!("../../../../../crates/vibex-settings-ui/src/sections_connections.rs");
    let page = connections_ui
        .split_once("pub fn render_connections_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_operator_access_section("))
        .map(|(body, _)| body)
        .expect("the NSH Connections page should remain inspectable");
    assert!(
        page.contains("ActiveSettingsModal::ConnectionsConfirmRemove"),
        "the row's Remove item must open the confirmation"
    );
    let remove_item = page
        .split_once("loc.tr(\"Remove\", \"移除\", \"移除\")")
        .and_then(|(_, tail)| tail.split_once("ActiveSettingsModal::ConnectionsConfirmRemove"))
        .map(|(body, _)| body)
        .expect("the Remove menu action should remain inspectable");
    assert!(
        !remove_item.contains("row.ssh_maintenance_busy"),
        "Remove must stay actionable; an unpaired profile has no other way out"
    );

    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let confirm = modals_ui
        .split_once("ActiveSettingsModal::ConnectionsConfirmRemove")
        .and_then(|(_, tail)| tail.split_once("ActiveSettingsModal::ConnectionsConfirmUninstall"))
        .map(|(body, _)| body)
        .expect("the removal confirmation modal should remain inspectable");
    assert!(confirm.contains("render_confirm_modal("));
    assert!(confirm.contains("SettingsCommand::ConnectionsRemove"));

    let source = crate::app::app_source();
    let remove = source
        .split_once("    fn remove_ssh_connection(")
        .and_then(|(_, tail)| tail.split_once("\n    fn probe_connections_host("))
        .map(|(body, _)| body)
        .expect("the connection removal should remain inspectable");
    assert!(
        remove.contains("profiles.retain(") || remove.contains("profiles.remove("),
        "removal has to change the profile store, not only the rendered list"
    );
    assert!(remove.contains("store.save(&profiles)"));
    assert!(remove.contains("remove_ssh_connection_runtime"));
    assert!(
        remove.contains("report_connections_failure"),
        "a refused write must be announced on the hint layer"
    );

    let teardown = source
        .split_once("    fn remove_ssh_connection_runtime(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Releases the local authority"))
        .map(|(body, _)| body)
        .expect("the workbench teardown should remain inspectable");
    assert!(teardown.contains("ssh_provisioning_snapshot"));
    assert!(teardown.contains("ssh_tunnel_generation"));
    assert!(teardown.contains("remove_runtime(runtime_id, cx)"));
}

/// The Settings NSH palette builder delegates to the shared NSH host
/// palette builder and also resolves swatch tokens directly. Every semantic
/// role read by either file must be one the shared token source actually
/// authors.
#[test]
fn connections_page_only_reads_authored_semantic_roles() {
    let settings_host = include_str!("../../settings_nsh_host.rs");
    let nsh_host = include_str!("../../nsh_host.rs");
    let default_dark = vibex_ui::default_theme(GpuiThemeMode::Dark);
    let authored: BTreeSet<&str> = default_dark
        .tokens
        .iter()
        .map(|token| token.name.as_ref())
        .collect();
    let mut checked = 0;
    for (source_name, source) in [("settings_nsh_host", settings_host), ("nsh_host", nsh_host)] {
        for (index, _) in source.match_indices("semantic_color(") {
            let remainder = source[index + "semantic_color(".len()..].trim_start();
            let Some(after_quote) = remainder.strip_prefix('"') else {
                continue;
            };
            let (role, _) = after_quote
                .split_once('"')
                .expect("a semantic role name ends its literal");
            assert!(
                authored.contains(role),
                "{source_name} reads unknown semantic role {role:?}"
            );
            checked += 1;
        }
    }
    let swatch = settings_host
        .split_once("pub(crate) fn swatch_for_definition(")
        .and_then(|(_, tail)| tail.split_once("\npub(crate) fn build_theme_palette_cards("))
        .map(|(body, _)| body)
        .expect("swatch_for_definition should remain inspectable");
    for (index, _) in swatch.match_indices("tok(\"") {
        let remainder = &swatch[index + "tok(\"".len()..];
        let (role, _) = remainder
            .split_once('"')
            .expect("a swatch semantic role name ends its literal");
        assert!(
            authored.contains(role),
            "swatch_for_definition reads unknown semantic role {role:?}"
        );
        checked += 1;
    }
    assert!(
        checked >= 2,
        "the Settings NSH host should read authored semantic roles"
    );
}

/// The import button lives on the settings page, and the settings page is
/// itself a dialog, so opening the import flow inside NSH must never gate
/// on `has_active_dialog` and must trigger `start_browser_profile_scan`.
#[test]
fn choosing_a_browser_profile_opens_its_dialog_over_the_settings_dialog() {
    let tools_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_tools.rs");
    let browser_page = tools_ui
        .split_once("pub fn render_browser_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_computer_page("))
        .map(|(body, _)| body)
        .expect("the NSH browser page should remain inspectable");
    assert!(browser_page.contains("ActiveSettingsModal::BrowserProfileImport"));
    assert!(browser_page.contains("SettingsCommand::ScanBrowserProfiles"));

    let source = crate::app::app_source();
    let handler = source
        .split_once("SettingsCommand::ScanBrowserProfiles =>")
        .and_then(|(_, tail)| tail.split_once("SettingsCommand::ImportBrowserProfile"))
        .map(|(body, _)| body)
        .expect("ScanBrowserProfiles handler should remain inspectable");
    assert!(handler.contains("self.start_browser_profile_scan(cx)"));
    assert!(
        !handler.contains("has_active_dialog"),
        "an active-dialog guard here swallows the click: settings is a dialog"
    );
}

/// The automatic panel is a decision on the page, not a side effect of the
/// master switch, and its row says what it will and will not do.
///
/// Three properties are load-bearing: the switch exists at all (a reader
/// must be able to keep computer use without a window appearing), the row
/// lives in the panel group rather than with approval, and the automatic
/// open never inherits the saved shell — it is a floating strip whatever
/// the reader chose for their own opens, because the Agent works behind it.
#[test]
fn the_automatic_panel_is_its_own_switch_inside_the_panel_group() {
    let tools_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_tools.rs");
    let page = tools_ui
        .split_once("pub fn render_computer_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_phone_page("))
        .map(|(body, _)| body)
        .expect("the NSH computer settings page should remain inspectable");
    assert!(page.contains("cu.auto_open_panel"));
    assert!(page.contains("SettingsCommand::SetComputerAutoOpenPanel("));
    let panel_group = page
        .split_once("let panel_card = settings_card(")
        .and_then(|(_, tail)| tail.split_once("// -- Approval"))
        .or_else(|| {
            page.split_once("let panel_card = settings_card(")
                .and_then(|(_, tail)| tail.split_once("let approval"))
        })
        .map(|(body, _)| body)
        .expect("the panel group should be one inspectable card");
    assert!(
        panel_group.contains("SetComputerPanelMode")
            && panel_group.contains("SetComputerAutoOpenPanel")
            && panel_group.contains("SetComputerAutoOpenPanelInSayGo"),
        "the automatic switch belongs beside the panel it opens"
    );
    assert!(
        !panel_group.contains("SetComputerApprovalPolicy"),
        "opening a window is not an approval decision"
    );

    let source = crate::app::app_source();
    let opener = source
        .split_once("    pub(crate) fn open_computer_panel_for_agent(")
        .and_then(|(_, tail)| tail.split_once("\n    /// The shell the panel should open in."))
        .map(|(body, _)| body)
        .expect("the automatic opener should remain inspectable");
    assert!(opener.contains("self.ui_state.computer.auto_open_panel"));
    assert!(opener.contains("ComputerPanelMode::Floating"));
    assert!(
        !opener.contains("self.computer_panel_mode()"),
        "the automatic open must not follow the saved shell"
    );
    assert!(
        opener.contains("agent_session_id"),
        "the panel has to know which Agent it was raised for"
    );

    let toggle = source
        .split_once("    fn set_computer_panel_mode(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Opens the panel, optionally replacing"))
        .map(|(body, _)| body)
        .expect("the shell toggle should remain inspectable");
    assert!(toggle.contains("self.computer_panel_open_mode != Some(mode)"));
    assert!(
        !toggle.contains("if self.ui_state.computer.panel_mode == mode {\n            return;"),
        "the toggle must not early-return on the preference"
    );
}

#[test]
fn saygo_suppresses_auto_computer_panel_only_for_real_screen_saygo_sessions() {
    let saygo_comp_sid = vibex_core::ComputerSessionId::new();
    let saygo_ephemeral_sid = VibexSessionId::new();
    let other_comp_sid = vibex_core::ComputerSessionId::new();
    let other_agent_sid = VibexSessionId::new();

    let make_live = |scope: vibex_core::BotLiveCaptureScope,
                     phase: vibex_core::BotLiveCoPilotPhase| {
        vibex_core::BotLiveCoPilotSnapshot {
            seq: 1,
            session_id: vibex_core::BotLiveSessionId::new(),
            bot_id: vibex_core::BotId::new(),
            bot_name: "Capsule".to_string(),
            mode: vibex_core::BotLiveCoPilotMode::CoOp,
            capture_scope: scope,
            phase,
            expression_hint: vibex_core::BotLiveExpressionHint::Listening,
            speaking: false,
            muted: false,
            speak_replies: false,
            stt_model_downloading: false,
            stt_download_percent: None,
            scene_generation: 1,
            latest_pointer: None,
            pending_confirm: None,
            overlay_shapes: Vec::new(),
            demo_recording: None,
            linked_worker_sessions: Vec::new(),
            computer_session_id: Some(saygo_comp_sid.clone()),
            ephemeral_agent_session_id: Some(saygo_ephemeral_sid.clone()),
            capabilities: vibex_core::BotLivePlatformCapabilities {
                display_server: vibex_core::ComputerPlatform::LinuxWayland,
                audio_capture: vibex_core::BotLiveCapabilitySupport::Full,
                audio_playback: vibex_core::BotLiveCapabilitySupport::Full,
                cua_driver_version: None,
                cua_driver_meets_floor: true,
                cua_persistent_transport: true,
                cua_agent_cursor: false,
                cua_diff_observation: true,
                physical_input_monitor: vibex_core::BotLiveCapabilitySupport::Degraded,
                click_through_overlay: vibex_core::BotLiveCapabilitySupport::Full,
                capture_hud_exclusion: vibex_core::BotLiveCapabilitySupport::Degraded,
                virtual_desktop_fallback: vibex_core::BotLiveCapabilitySupport::Full,
                notes: Vec::new(),
            },
            started_at_ms: 1_000,
            last_activity_at_ms: 1_000,
        }
    };

    let real_live = make_live(
        vibex_core::BotLiveCaptureScope::ActiveWindow,
        vibex_core::BotLiveCoPilotPhase::Listening,
    );
    // Active SayGo controlling the real screen suppresses auto-open by default
    // for both `live_act` (computer_session_id) and `BotAgentLiveBackend` (ephemeral_agent_session_id).
    assert!(should_suppress_auto_computer_panel_for_saygo(
        false,
        false,
        Some(&real_live),
        Some(&saygo_comp_sid),
        &other_agent_sid,
    ));
    assert!(should_suppress_auto_computer_panel_for_saygo(
        false,
        false,
        Some(&real_live),
        Some(&other_comp_sid),
        &saygo_ephemeral_sid,
    ));
    // Unrelated regular Agents still auto-open the computer panel even while SayGo is active.
    assert!(!should_suppress_auto_computer_panel_for_saygo(
        false,
        false,
        Some(&real_live),
        Some(&other_comp_sid),
        &other_agent_sid,
    ));
    // Explicit user opt-in allows the floating panel during SayGo.
    assert!(!should_suppress_auto_computer_panel_for_saygo(
        true,
        false,
        Some(&real_live),
        Some(&saygo_comp_sid),
        &saygo_ephemeral_sid,
    ));
    // Virtual desktop always keeps its viewport auto-open.
    assert!(!should_suppress_auto_computer_panel_for_saygo(
        false,
        true,
        Some(&real_live),
        Some(&saygo_comp_sid),
        &saygo_ephemeral_sid,
    ));
    let vdesk_live = make_live(
        vibex_core::BotLiveCaptureScope::VirtualDesktop,
        vibex_core::BotLiveCoPilotPhase::Listening,
    );
    assert!(!should_suppress_auto_computer_panel_for_saygo(
        false,
        false,
        Some(&vdesk_live),
        Some(&saygo_comp_sid),
        &saygo_ephemeral_sid,
    ));
}

/// A machine with no driver cannot turn computer use on, and the switch
/// says so instead of silently refusing: the control dims while still
/// routing clicks to the host handler, which answers with the install tip
/// that lifts the gate.
#[test]
fn the_computer_switch_is_disabled_until_a_driver_can_answer() {
    let tools_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_tools.rs");
    let page = tools_ui
        .split_once("pub fn render_computer_page(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_phone_page("))
        .map(|(body, _)| body)
        .expect("the NSH computer settings page should remain inspectable");
    assert!(page.contains("let driver_gate = matches!("));
    assert!(page.contains("ComputerReadinessKind::DriverMissing"));
    assert!(page.contains("ComputerReadinessKind::DriverUnresponsive"));
    assert!(page.contains("SettingsCommand::SetComputerEnabled(!enabled)"));

    let source = crate::app::app_source();
    let dispatch = source
        .split_once("SettingsCommand::SetComputerEnabled(enabled) =>")
        .and_then(|(_, tail)| tail.split_once("SettingsCommand::SetComputerVirtualDesktop("))
        .map(|(body, _)| body)
        .expect("SetComputerEnabled handler should remain inspectable");
    assert!(dispatch.contains("self.handle_nsh_set_computer_enabled(enabled, cx)"));
    let handler = source
        .split_once("    fn handle_nsh_set_computer_enabled(")
        .and_then(|(_, tail)| tail.split_once("\n    fn handle_nsh_set_speech_enabled("))
        .map(|(body, _)| body)
        .expect("handle_nsh_set_computer_enabled should remain inspectable");
    assert!(handler.contains(".installs_driver()"));
    assert!(handler.contains("SettingsOperationNotice::info(computer_driver_gate_tip())"));

    assert!(computer_driver_gate_tip().contains("Install the desktop driver"));
}

#[test]
fn settings_search_returns_concrete_localized_candidates() {
    let english = locale::strings(locale::ResolvedLocale::En);
    let font_candidates = settings_search_candidates_for_query("font", english);
    assert!(font_candidates.iter().any(|candidate| {
        candidate.section == SettingsSection::Appearance && candidate.title == "Code font"
    }));
    assert!(
        font_candidates
            .iter()
            .all(|candidate| candidate.section == SettingsSection::Appearance)
    );

    let shortcut_candidates = settings_search_candidates_for_query("sidebar", english);
    assert!(shortcut_candidates.iter().any(|candidate| {
        candidate.section == SettingsSection::Shortcuts && candidate.title == "Toggle sidebar"
    }));

    let simplified = locale::strings(locale::ResolvedLocale::ZhCn);
    let notification_candidates = settings_search_candidates_for_query("通知", simplified);
    assert!(notification_candidates.iter().any(|candidate| {
        candidate.section == SettingsSection::General && candidate.keywords.contains(&"通知")
    }));
    assert!(notification_candidates.iter().any(|candidate| {
        candidate.section == SettingsSection::Session && candidate.keywords.contains(&"需要输入")
    }));
    assert!(notification_candidates.iter().any(|candidate| {
        candidate.section == SettingsSection::Session && candidate.keywords.contains(&"failed")
    }));
    let collapse_candidates = settings_search_candidates_for_query("collapse", english);
    assert!(collapse_candidates.iter().any(|candidate| {
        candidate.section == SettingsSection::Session
            && candidate.title == "Auto-collapse tool calls"
    }));
    assert!(settings_search_candidates_for_query("", english).is_empty());
}

#[test]
fn settings_search_selection_wraps_across_candidates() {
    assert_eq!(wrap_settings_search_selection(0, -1, 4), 3);
    assert_eq!(wrap_settings_search_selection(3, 1, 4), 0);
    assert_eq!(wrap_settings_search_selection(2, 1, 4), 3);
    assert_eq!(wrap_settings_search_selection(0, 1, 0), 0);
    assert_eq!(
        vibex_settings_ui::search::wrap_search_selection(0, -1, 4),
        3
    );
    assert_eq!(vibex_settings_ui::search::wrap_search_selection(3, 1, 4), 0);
}

#[test]
fn data_settings_probe_runs_off_the_render_path_with_loading_state() {
    let system_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs");
    let data_page = system_ui
        .split_once("pub fn render_data_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_developer_section("))
        .map(|(body, _)| body)
        .expect("NSH data settings page should remain inspectable");
    assert!(!data_page.contains("storage_usage("));
    assert!(data_page.contains("StorageUsageSnapshot::Loading"));
    assert!(data_page.contains("snap.storage_pending"));

    let source = crate::app::app_source();
    let probe = source
        .split_once("    fn start_storage_usage_probe(")
        .and_then(|(_, tail)| tail.split_once("\n    fn start_browser_profile_scan("))
        .map(|(body, _)| body)
        .expect("storage usage probe should remain inspectable");
    assert!(probe.contains("cx.background_spawn"));
    assert!(probe.contains("storage_usage(&home).ok()"));
    assert!(probe.contains("SettingsStorageUsageState::Loading"));
    assert!(probe.contains("SettingsStorageUsageState::Ready"));
    assert!(probe.contains("cx.notify()"));
}

#[test]
fn data_settings_displays_agent_installations_and_cleanup_controls() {
    let system_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs");
    let data_page = system_ui
        .split_once("pub fn render_data_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_developer_section("))
        .map(|(body, _)| body)
        .expect("NSH data settings page should remain inspectable");

    assert!(data_page.contains("s.agent_installations_bytes"));
    assert!(data_page.contains("Agent runtimes"));
    for modal_variant in [
        "ActiveSettingsModal::ConfirmClearSessionsAndAttachments",
        "ActiveSettingsModal::ConfirmClearTerminalData",
        "ActiveSettingsModal::ConfirmClearDiagnosticData",
    ] {
        assert!(
            data_page.contains(modal_variant),
            "data page must open confirmation modal {modal_variant}"
        );
    }
    assert_eq!(data_page.matches("cleanup_disabled,").count(), 3);
}

#[test]
fn data_settings_cleanup_requires_confirmation_and_refreshes_usage() {
    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    for (modal_arm, cmd) in [
        (
            "ActiveSettingsModal::ConfirmClearSessionsAndAttachments",
            "SettingsCommand::ClearSessionsAndAttachments",
        ),
        (
            "ActiveSettingsModal::ConfirmClearTerminalData",
            "SettingsCommand::ClearTerminalData",
        ),
        (
            "ActiveSettingsModal::ConfirmClearDiagnosticData",
            "SettingsCommand::ClearDiagnosticData",
        ),
    ] {
        assert!(modals_ui.contains(modal_arm));
        assert!(modals_ui.contains(cmd));
    }

    let source = crate::app::app_source();
    let cleanup = source
        .split_once("    fn clear_storage_data(")
        .and_then(|(_, tail)| tail.split_once("\n    fn network_proxy("))
        .map(|(body, _)| body)
        .expect("storage cleanup action should remain inspectable");
    assert!(cleanup.contains("gpui_tokio::Tokio::spawn"));
    assert!(cleanup.contains("runtime.clear_storage(kind).await"));
    assert!(cleanup.contains("this.storage_cleanup_task = None"));
    assert!(cleanup.contains("this.start_storage_usage_probe(cx)"));
    assert_eq!(
        cleanup
            .matches("this.start_storage_usage_probe(cx)")
            .count(),
        3
    );
    assert!(cleanup.contains("workbench.load_agent_overview(cx)"));
    assert!(cleanup.contains("workbench.load_agent_session_terminals("));
}

#[test]
fn rc_import_offers_a_confirmed_local_migration() {
    let system_ui = include_str!("../../../../../crates/vibex-settings-ui/src/sections_system.rs");
    let data_page = system_ui
        .split_once("pub fn render_data_section(")
        .and_then(|(_, tail)| tail.split_once("pub fn render_developer_section("))
        .map(|(body, _)| body)
        .expect("NSH data settings page should remain inspectable");
    assert!(data_page.contains("snap.rc_import_available"));
    assert!(data_page.contains("ActiveSettingsModal::ConfirmImportRcData"));

    let modals_ui = include_str!("../../../../../crates/vibex-settings-ui/src/modals.rs");
    let confirmation = modals_ui
        .split_once("ActiveSettingsModal::ConfirmImportRcData =>")
        .and_then(|(_, tail)| tail.split_once("ActiveSettingsModal::ConfirmClearBrowserData =>"))
        .map(|(body, _)| body)
        .expect("RC import confirmation modal should remain inspectable");
    assert!(confirmation.contains("SettingsCommand::ImportRcData"));
    // The dialog has to state the schema risk before anything is staged.
    assert!(confirmation.contains("different database schemas"));
    assert!(confirmation.contains("the current data is restored"));

    let source = crate::app::app_source();
    let handler = source
        .split_once("SettingsCommand::ImportRcData =>")
        .and_then(|(_, tail)| tail.split_once("SettingsCommand::ClearDiagnosticData =>"))
        .map(|(body, _)| body)
        .expect("ImportRcData command handler should remain inspectable");
    assert!(handler.contains("wb.begin_rc_import(cx)"));

    let staging = source
        .split_once("    fn begin_rc_import(")
        .and_then(|(_, tail)| tail.split_once("\n    fn restart_local_runtime_for_rc_import("))
        .map(|(body, _)| body)
        .expect("RC import staging should remain inspectable");
    assert!(staging.contains(".rc_import(MutationRequest::new(RcImportPayload::default()))"));
    assert!(staging.contains("this.rc_import_task = None"));
    assert!(staging.contains("this.restart_local_runtime_for_rc_import(cx)"));

    let restart = source
        .split_once("    fn restart_local_runtime_for_rc_import(")
        .and_then(|(_, tail)| tail.split_once("\n    fn boot_remote_runtime("))
        .map(|(body, _)| body)
        .expect("RC import restart should remain inspectable");
    // The staged database is applied by the next runtime start, so the
    // shell retires the current runtime instead of swapping files under it.
    assert!(restart.contains("self.retire_local_runtime(cx)"));
    assert!(restart.contains("self.boot_local_runtime(cx)"));
}

#[test]
fn rc_import_prompt_is_one_time_and_stable_only() {
    let source = crate::app::app_source();
    let prompt = source
        .split_once("    fn begin_rc_import_prompt(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Imports the detected RC data"))
        .map(|(body, _)| body)
        .expect("RC import prompt should remain inspectable");
    // Only the packaged stable shell, only as the local authority, only on
    // a first launch, only while RC data exists, and only before the user
    // answered.
    assert!(prompt.contains("DesktopRuntimeMode::ReleaseStable"));
    assert!(prompt.contains("self.boot_remote_runtime().is_some()"));
    assert!(prompt.contains("config.database_path.is_file()"));
    assert!(prompt.contains("rc_import_prompt_answered(&config.home_dir)"));
    assert!(prompt.contains("rc_import_source(&base_home)"));
    // A dismissal must still answer, or the deferred boot would never run.
    assert!(prompt.contains(".overlay_closable(false)"));
    assert!(prompt.contains(".keyboard(false)"));
    assert!(prompt.contains("this.decline_rc_import_prompt("));

    let decline = source
        .split_once("    fn decline_rc_import_prompt(")
        .and_then(|(_, tail)| {
            tail.split_once("\n    /// Stages an RC data import from the settings page")
        })
        .map(|(body, _)| body)
        .expect("RC import decline should remain inspectable");
    assert!(decline.contains("record_rc_import_prompt_decision("));
    assert!(decline.contains("RcImportPromptDecision::Declined"));
    assert!(decline.contains("self.begin_runtime_start(cx)"));

    let accept = source
        .split_once("    fn import_rc_data_from_prompt(")
        .and_then(|(_, tail)| tail.split_once("\n    /// Remembers that the user declined"))
        .map(|(body, _)| body)
        .expect("RC import acceptance should remain inspectable");
    assert!(accept.contains("stage_rc_import(&source_home, &target_home)"));
    assert!(accept.contains("apply_pending_rc_import(&target_home)"));
    assert!(accept.contains("this.begin_runtime_start(cx)"));

    // The first launch consults the prompt before it starts the runtime,
    // deferred so the dialog's window already exists.
    let startup = source
        .split_once("        this.start_sidebar_auto_archive_schedule(cx);")
        .and_then(|(_, tail)| tail.split_once("        this.bind_to_window(window, cx);"))
        .map(|(body, _)| body)
        .expect("the workbench startup sequence should remain inspectable");
    assert!(startup.contains("window.defer(cx"));
    assert!(startup.contains("if !this.begin_rc_import_prompt(window, cx)"));
    assert!(startup.contains("this.begin_runtime_start(cx);"));
}

#[test]
fn settings_navigation_keeps_grouped_large_targets() {
    let bridge_src = include_str!("../../../../../crates/vibex-settings-ui/src/bridge.rs");
    let root_src = include_str!("../../../../../crates/vibex-settings-ui/src/lib.rs");

    assert!(bridge_src.contains(r#"("WORKSPACE", "工作区", "工作區")"#));
    assert!(bridge_src.contains(r#"("TOOLS & CONTROL", "工具与控制", "工具與控制")"#));
    assert!(bridge_src.contains(r#"("CONNECTIONS", "连接", "連線")"#));
    assert!(bridge_src.contains(r#"("SYSTEM", "系统", "系統")"#));
    // Basics, workspace, tools, connections, then system and about.
    let order = [
        "SettingsSection::General",
        "SettingsSection::Appearance",
        "SettingsSection::Layout",
        "SettingsSection::Shortcuts",
        "SettingsSection::Workbench",
        "SettingsSection::Session",
        "SettingsSection::Archived",
        "SettingsSection::Bot",
        "SettingsSection::HelperAi",
        "SettingsSection::RepoHub",
        "SettingsSection::Terminal",
        "SettingsSection::Browser",
        "SettingsSection::Computer",
        "SettingsSection::Phone",
        "SettingsSection::ComputeWorkers",
        "SettingsSection::Connections",
        "SettingsSection::OperatorAccess",
        "SettingsSection::Channels",
        "SettingsSection::Data",
        "SettingsSection::Developer",
        "SettingsSection::About",
    ];
    let nav_groups = bridge_src
        .split_once("pub const NAV_GROUPS:")
        .and_then(|(_, tail)| tail.split_once("];"))
        .map(|(body, _)| body)
        .expect("NAV_GROUPS should remain inspectable");
    let mut cursor = 0;
    for section in order {
        let offset = nav_groups[cursor..]
            .find(section)
            .unwrap_or_else(|| panic!("{section} should follow the previous group member"));
        cursor += offset + section.len();
    }
    assert!(root_src.contains("NAV_GROUPS"));
    assert!(root_src.contains("search_query"));
    let root_prod = root_src
        .split_once("#[cfg(test)]")
        .map(|(head, _)| head)
        .unwrap_or(root_src);
    assert!(
        !root_prod
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .any(|line| line.contains(".border")),
        "NSH settings root must have zero .border* calls"
    );
}

#[gpui::test]
fn stage_pages_preserve_bot_sidebar_mode_across_all_left_navigation_layouts(
    cx: &mut gpui::TestAppContext,
) {
    use vibex_desktop_model::SidebarLayoutStyle;

    struct StageNavProbe {
        workbench: Entity<VibexWorkbench>,
    }

    impl Render for StageNavProbe {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            self.workbench.clone()
        }
    }

    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    cx.update(gpui_tokio::init);
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        ui_state.bot_sidebar.enabled = true;
        ui_state.developer.workflows_beta = true;
        ui_state.workbench.sidebar_visible = true;
        let workbench =
            cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        StageNavProbe { workbench }
    });
    cx.run_until_parked();
    let workbench = probe.read_with(cx, |p, _| p.workbench.clone());

    for layout_style in [
        SidebarLayoutStyle::Classic,
        SidebarLayoutStyle::CompactDock,
        SidebarLayoutStyle::ActivityRail,
    ] {
        workbench.update(cx, |wb, cx| {
            wb.ui_state.sidebar.layout_style = layout_style;
            wb.ui_state.sidebar.auto_collapse_on_stage_page = false;
            wb.ui_state.workbench.sidebar_visible = true;
            wb.enter_bot_mode(cx);
            assert!(
                wb.is_bot_sidebar_active(),
                "{layout_style:?}: enters Bots sidebar"
            );
            assert!(wb.is_bot_stage_open(), "{layout_style:?}: enters Bot stage");

            wb.open_management(cx);
            assert_eq!(wb.ui_state.workbench.active_tab, "management");
            assert!(
                wb.bot_shell.bot_mode && wb.is_bot_sidebar_active(),
                "{layout_style:?}: Config Center must preserve Bot sidebar"
            );
            assert!(!wb.is_bot_stage_open());
            assert!(wb.capture_sidebar_shell_snapshot(cx).bot_mode);

            wb.open_usage(None, cx);
            assert_eq!(wb.ui_state.workbench.active_tab, "usage");
            assert!(
                wb.bot_shell.bot_mode && wb.is_bot_sidebar_active(),
                "{layout_style:?}: Usage Statistics must preserve Bot sidebar"
            );
            assert!(!wb.is_bot_stage_open());

            wb.open_forge_hub(None, None, false, cx);
            assert_eq!(wb.ui_state.workbench.active_tab, "forge");
            assert!(
                wb.bot_shell.bot_mode && wb.is_bot_sidebar_active(),
                "{layout_style:?}: Repo Hub must preserve Bot sidebar"
            );
            assert!(!wb.is_bot_stage_open());

            wb.open_workflows(cx);
            assert_eq!(wb.ui_state.workbench.active_tab, "workflows");
            assert!(
                wb.bot_shell.bot_mode && wb.is_bot_sidebar_active(),
                "{layout_style:?}: Workflows must preserve Bot sidebar"
            );
            assert!(!wb.is_bot_stage_open());

            // Clicking a Bot Room or New Bot returns the center stage to Bot Space.
            wb.select_bot_space_room("room-test".to_string(), cx);
            assert_eq!(wb.ui_state.workbench.active_tab, "agent");
            assert!(wb.is_bot_sidebar_active());
            assert!(wb.is_bot_stage_open());

            wb.open_management(cx);
            assert_eq!(wb.ui_state.workbench.active_tab, "management");
            assert!(wb.is_bot_sidebar_active());
            wb.open_create_bot_home(cx);
            assert_eq!(wb.ui_state.workbench.active_tab, "agent");
            assert!(wb.is_bot_stage_open());
        });
    }

    // ActivityRail auto-collapse & pillar return behavior from Bots + stage page.
    workbench.update(cx, |wb, cx| {
        wb.ui_state.sidebar.layout_style = SidebarLayoutStyle::ActivityRail;
        wb.ui_state.sidebar.auto_collapse_on_stage_page = true;
        wb.ui_state.workbench.sidebar_visible = true;
        wb.enter_bot_mode(cx);
        assert!(wb.is_bot_stage_open());

        wb.sync_activity_rail_stage_auto_collapse(true);
        wb.open_management(cx);
        assert_eq!(wb.ui_state.workbench.active_tab, "management");
        assert!(wb.is_bot_sidebar_active());
        assert!(!wb.is_bot_stage_open());
        assert!(!wb.ui_state.workbench.sidebar_visible);

        // Clicking the Bots pillar while on a stage page returns to Bot Space
        // and expands the auto-collapsed sidebar instead of toggling it closed.
        wb.activate_bots_domain_from_rail(cx);
        assert_eq!(wb.ui_state.workbench.active_tab, "agent");
        assert!(wb.is_bot_stage_open());
        assert!(wb.ui_state.workbench.sidebar_visible);

        // Clicking Projects pillar from Bots + stage page switches to Projects.
        wb.sync_activity_rail_stage_auto_collapse(true);
        wb.open_usage(None, cx);
        assert!(wb.is_bot_sidebar_active());
        assert!(!wb.ui_state.workbench.sidebar_visible);
        wb.activate_projects_domain_from_rail(cx);
        assert_eq!(wb.ui_state.workbench.active_tab, "agent");
        assert!(!wb.is_bot_sidebar_active());
        assert!(wb.ui_state.workbench.sidebar_visible);
    });

    // Navigating back from Bots + Config Center restores Bot Space, and
    // disabling Bot Workspace while on Config Center keeps Config Center open.
    cx.update(|window, cx| {
        workbench.update(cx, |wb, cx| {
            wb.ui_state.sidebar.layout_style = SidebarLayoutStyle::Classic;
            wb.enter_bot_mode(cx);
            wb.open_management(cx);
            assert_eq!(wb.ui_state.workbench.active_tab, "management");
            assert!(wb.is_bot_sidebar_active());

            assert!(wb.navigate_back(window, cx));
            assert_eq!(wb.ui_state.workbench.active_tab, "agent");
            assert!(wb.is_bot_stage_open());

            wb.open_management(cx);
            assert_eq!(wb.ui_state.workbench.active_tab, "management");
            assert!(wb.is_bot_sidebar_active());
            wb.set_bot_workspace_enabled(false, cx);
            assert!(!wb.bot_shell.bot_mode);
            assert_eq!(
                wb.ui_state.workbench.active_tab, "management",
                "disabling Bot Workspace from a stage page should keep the stage page open"
            );
        });
    });
}

#[gpui::test]
fn settings_commands_keep_working_after_close_to_tray_window_restore(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.executor().allow_parking();

    let mut workbench_slot = None;
    let first_window = cx.add_window(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let wb = cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        workbench_slot = Some(wb.clone());
        Root::new(wb, window, cx)
    });
    let workbench = workbench_slot.expect("workbench should initialize");
    let settings = workbench.read_with(cx, |wb, _| wb.settings_view.clone());
    let first_window_id = first_window.window_id();

    // Open Settings on window 1, draw so NSH mounts, and verify commands dispatch.
    first_window
        .update(cx, |_, window, cx| {
            workbench.update(cx, |wb, cx| wb.open_settings(window, cx));
        })
        .expect("first window should open settings");
    cx.run_until_parked();
    first_window
        .update(cx, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("first window should draw settings");
    cx.run_until_parked();

    let first_bridge = settings.read_with(cx, |settings, _| {
        let host = settings
            .nsh_host
            .as_ref()
            .expect("settings NSH host should mount on window 1");
        assert_eq!(host.window_id, first_window_id);
        host.bridge.clone()
    });
    first_bridge.send(SettingsCommand::SelectSection(SettingsSection::About));
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |settings, _| settings.active_section),
        SettingsSection::About
    );

    // Simulate closing window 1 to the system tray (preserving `workbench`).
    first_window
        .update(cx, |_, window, cx| {
            workbench.update(cx, |wb, cx| wb.prepare_for_window_close(window, cx));
            window.remove_window();
        })
        .expect("first window should close to tray");
    cx.run_until_parked();
    assert!(
        settings.read_with(cx, |settings, _| settings.nsh_host.is_none()),
        "prepare_for_window_close must tear down the window-bound Settings NSH host"
    );

    // Restore a fresh window 2 hosting the retained workbench and reopen Settings.
    let second_window = cx.add_window(|window, cx| Root::new(workbench.clone(), window, cx));
    let second_window_id = second_window.window_id();
    assert_ne!(first_window_id, second_window_id);
    second_window
        .update(cx, |_, window, cx| {
            workbench.update(cx, |wb, cx| {
                wb.bind_to_window(window, cx);
                wb.open_settings(window, cx);
            });
        })
        .expect("second window should rebind and open settings");
    cx.run_until_parked();
    second_window
        .update(cx, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("second window should draw settings");
    cx.run_until_parked();

    let second_bridge = settings.read_with(cx, |settings, _| {
        let host = settings
            .nsh_host
            .as_ref()
            .expect("settings NSH host should remount on window 2");
        assert_eq!(host.window_id, second_window_id);
        host.bridge.clone()
    });
    second_bridge.send(SettingsCommand::SelectSection(SettingsSection::Appearance));
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |settings, _| settings.active_section),
        SettingsSection::Appearance,
        "section clicks must dispatch after restoring from tray"
    );

    second_bridge.send(SettingsCommand::CloseDialog);
    cx.run_until_parked();
    assert!(
        !workbench.read_with(cx, |wb, _| wb.settings_open),
        "close button command must close Settings on the restored window"
    );
    let second_has_dialog = second_window
        .update(cx, |_, window, cx| window.has_active_dialog(cx))
        .expect("second window should remain alive");
    assert!(!second_has_dialog);

    // Defensive check: even if a window is replaced without `prepare_for_window_close`,
    // `ensure_nsh_host` detects the window_id change and rebinds to the new window.
    second_window
        .update(cx, |_, window, cx| {
            workbench.update(cx, |wb, cx| wb.open_settings(window, cx));
        })
        .expect("second window should reopen settings");
    cx.run_until_parked();
    second_window
        .update(cx, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("second window should draw reopened settings");
    cx.run_until_parked();

    let third_window = cx.add_window(|window, cx| Root::new(workbench.clone(), window, cx));
    let third_window_id = third_window.window_id();
    second_window
        .update(cx, |_, window, _| window.remove_window())
        .expect("second window should close directly");
    cx.run_until_parked();

    third_window
        .update(cx, |_, window, cx| {
            settings.update(cx, |settings, cx| {
                settings.closing_dialog = false;
                settings.ensure_nsh_host(window, cx);
            });
        })
        .expect("third window should rebind settings NSH host");
    cx.run_until_parked();

    let third_bridge = settings.read_with(cx, |settings, _| {
        let host = settings
            .nsh_host
            .as_ref()
            .expect("settings NSH host should remount on window 3");
        assert_eq!(host.window_id, third_window_id);
        host.bridge.clone()
    });
    third_bridge.send(SettingsCommand::SelectSection(SettingsSection::Developer));
    cx.run_until_parked();
    assert_eq!(
        settings.read_with(cx, |settings, _| settings.active_section),
        SettingsSection::Developer,
        "commands must dispatch on window 3 after direct window replacement"
    );

    cx.update(|cx| {
        settings.update(cx, |settings, cx| settings.stop_nsh_host(cx));
    });
    cx.run_until_parked();
}

#[gpui::test]
fn management_and_workflow_nsh_commands_keep_working_after_window_restore(cx: &mut TestAppContext) {
    use vibex_desktop_model::ManagementSection;

    cx.update(gpui_component::init);
    cx.update(hint_layer::init);
    cx.update(|cx| cx.set_reduce_motion(true));
    cx.executor().allow_parking();

    let mut workbench_slot = None;
    let first_window = cx.add_window(|window, cx| {
        let mut ui_state = DesktopUiStateV1::default();
        ui_state.appearance.locale = LocaleMode::En;
        let wb = cx.new(|cx| VibexWorkbench::with_initial_state(None, ui_state, None, window, cx));
        workbench_slot = Some(wb.clone());
        Root::new(wb, window, cx)
    });
    let workbench = workbench_slot.expect("workbench should initialize");
    let (management, workflows) = workbench.read_with(cx, |wb, _| {
        (
            wb.management_view.clone(),
            wb.workflow_flowchart_view.clone(),
        )
    });
    let first_window_id = first_window.window_id();

    // Mount both Config Center and Workflows NSH hosts on window 1.
    first_window
        .update(cx, |_, window, cx| {
            management.update(cx, |mgmt, cx| {
                mgmt.ensure_nsh_host_for_window(true, window, cx);
            });
            workflows.update(cx, |wf, cx| {
                wf.ensure_nsh_host(window, cx);
            });
        })
        .expect("first window should mount management and workflow NSH hosts");
    cx.run_until_parked();

    assert_eq!(
        management.read_with(cx, |mgmt, _| mgmt.nsh_host_window_id()),
        Some(first_window_id)
    );
    assert_eq!(
        workflows.read_with(cx, |wf, _| wf.nsh_host_window_id()),
        Some(first_window_id)
    );
    assert!(management.read_with(cx, |mgmt, _| {
        mgmt.send_test_nsh_command(vibex_management_ui::ManagementCommand::SelectSection {
            section: ManagementSection::Providers,
            discard_dirty: true,
        })
    }));
    assert!(workflows.read_with(cx, |wf, _| {
        wf.send_test_nsh_command(crate::workflow_nsh::WorkflowNshCommand::ZoomDelta(0.1))
    }));
    cx.run_until_parked();
    assert_eq!(
        management.read_with(cx, |mgmt, _| mgmt.active_section()),
        ManagementSection::Providers
    );
    assert!((workflows.read_with(cx, |wf, _| wf.zoom_for_test()) - 1.1).abs() < 1e-4);

    // Close window 1 to tray: both NSH hosts must be torn down cleanly.
    first_window
        .update(cx, |_, window, cx| {
            workbench.update(cx, |wb, cx| wb.prepare_for_window_close(window, cx));
            window.remove_window();
        })
        .expect("first window should close cleanly");
    cx.run_until_parked();
    assert_eq!(
        management.read_with(cx, |mgmt, _| mgmt.nsh_host_window_id()),
        None
    );
    assert_eq!(
        workflows.read_with(cx, |wf, _| wf.nsh_host_window_id()),
        None
    );

    // Restore window 2, remount both hosts, and verify commands keep dispatching.
    let second_window = cx.add_window(|window, cx| Root::new(workbench.clone(), window, cx));
    let second_window_id = second_window.window_id();
    second_window
        .update(cx, |_, window, cx| {
            workbench.update(cx, |wb, cx| wb.bind_to_window(window, cx));
            management.update(cx, |mgmt, cx| {
                mgmt.ensure_nsh_host_for_window(true, window, cx);
            });
            workflows.update(cx, |wf, cx| {
                wf.ensure_nsh_host(window, cx);
            });
        })
        .expect("second window should remount management and workflow NSH hosts");
    cx.run_until_parked();

    assert_eq!(
        management.read_with(cx, |mgmt, _| mgmt.nsh_host_window_id()),
        Some(second_window_id)
    );
    assert_eq!(
        workflows.read_with(cx, |wf, _| wf.nsh_host_window_id()),
        Some(second_window_id)
    );
    assert!(management.read_with(cx, |mgmt, _| {
        mgmt.send_test_nsh_command(vibex_management_ui::ManagementCommand::SelectSection {
            section: ManagementSection::Skills,
            discard_dirty: true,
        })
    }));
    assert!(workflows.read_with(cx, |wf, _| {
        wf.send_test_nsh_command(crate::workflow_nsh::WorkflowNshCommand::ZoomDelta(0.1))
    }));
    cx.run_until_parked();
    assert_eq!(
        management.read_with(cx, |mgmt, _| mgmt.active_section()),
        ManagementSection::Skills
    );
    assert!((workflows.read_with(cx, |wf, _| wf.zoom_for_test()) - 1.2).abs() < 1e-4);

    // Defensive check without `prepare_for_window_close`: window 3 detects
    // the stale window_id via `needs_host_reset` and rebinds both command loops.
    let third_window = cx.add_window(|window, cx| Root::new(workbench.clone(), window, cx));
    let third_window_id = third_window.window_id();
    second_window
        .update(cx, |_, window, _| window.remove_window())
        .expect("second window should close directly");
    cx.run_until_parked();

    third_window
        .update(cx, |_, window, cx| {
            management.update(cx, |mgmt, cx| {
                mgmt.ensure_nsh_host_for_window(true, window, cx);
            });
            workflows.update(cx, |wf, cx| {
                wf.ensure_nsh_host(window, cx);
            });
        })
        .expect("third window should detect stale window_id and rebind hosts");
    cx.run_until_parked();

    assert_eq!(
        management.read_with(cx, |mgmt, _| mgmt.nsh_host_window_id()),
        Some(third_window_id)
    );
    assert_eq!(
        workflows.read_with(cx, |wf, _| wf.nsh_host_window_id()),
        Some(third_window_id)
    );
    assert!(management.read_with(cx, |mgmt, _| {
        mgmt.send_test_nsh_command(vibex_management_ui::ManagementCommand::SelectSection {
            section: ManagementSection::Mcp,
            discard_dirty: true,
        })
    }));
    assert!(workflows.read_with(cx, |wf, _| {
        wf.send_test_nsh_command(crate::workflow_nsh::WorkflowNshCommand::ZoomReset)
    }));
    cx.run_until_parked();
    assert_eq!(
        management.read_with(cx, |mgmt, _| mgmt.active_section()),
        ManagementSection::Mcp
    );
    assert!((workflows.read_with(cx, |wf, _| wf.zoom_for_test()) - 1.0).abs() < 1e-4);

    cx.update(|cx| {
        management.update(cx, |mgmt, cx| mgmt.stop_nsh_host(cx));
        workflows.update(cx, |wf, cx| wf.stop_nsh_host(cx));
    });
    cx.run_until_parked();
}
