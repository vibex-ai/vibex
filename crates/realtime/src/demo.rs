//! Semantic workflow recorder and replay compiler for Bot Live Co-Pilot
//! `Demonstrate` ("show me") mode (M3).
//!
//! Design invariants:
//! - Captures grounded AX semantic steps (`element_ref` + `ax_role` + `ax_name`
//!   + canonical `app_id`) first, with logical coordinates strictly as fallback.
//! - Redacts steps hitting credential applications or secure fields
//!   (`redacted: true`, stripping names/refs/summaries and skipping them on replay).
//! - Never captures raw keystroke text or passwords; coalesces keyboard activity
//!   into safe non-sensitive timing markers.
//! - Compiles recorded steps into structured Markdown for owner-confirmed
//!   persistence in Bot `MEMORY.md` / topic memory (with Undo journal).

use serde_json::{Value, json};
use uuid::Uuid;
use vibex_core::{
    BOT_LIVE_MAX_DEMO_STEPS, BotLiveDemoRecording, BotLiveDemoStep, BotLiveDemoStepKind,
    BotLivePointerGesture, DeicticPointerContext, is_credential_application,
};

/// Minimum time window (ms) to deduplicate repeated clicks on the same target.
const DEMO_CLICK_DEDUP_WINDOW_MS: i64 = 250;
/// Minimum interval (ms) between coalesced non-sensitive keyboard step markers.
const DEMO_KEY_COALESCE_WINDOW_MS: i64 = 800;

/// One replayable computer-use step compiled from a recorded demonstration.
#[derive(Debug, Clone, PartialEq)]
pub struct DemoReplayStep {
    pub index: u32,
    pub summary: String,
    pub app_id: String,
    pub window_id: Option<String>,
    pub ax_role: Option<String>,
    pub ax_name: Option<String>,
    pub point: Option<(f64, f64)>,
    pub kind: &'static str,
    pub payload: Value,
}

/// Stateful recorder for a single `Demonstrate` ("show me") session.
#[derive(Debug, Clone)]
pub struct DemoRecorder {
    recording_id: String,
    title: String,
    started_at_ms: i64,
    updated_at_ms: i64,
    steps: Vec<BotLiveDemoStep>,
    replay_running: bool,
    last_replay_summary: Option<String>,
    saved_memory_journal_id: Option<String>,
}

impl DemoRecorder {
    pub fn new(title: impl Into<String>, started_at_ms: i64) -> Self {
        let title_str = title.into();
        let clean_title = if title_str.trim().is_empty() {
            "Demonstrated workflow".to_string()
        } else {
            title_str.trim().chars().take(80).collect()
        };
        Self {
            recording_id: format!("demo_{}", Uuid::new_v4().simple()),
            title: clean_title,
            started_at_ms,
            updated_at_ms: started_at_ms,
            steps: Vec::new(),
            replay_running: false,
            last_replay_summary: None,
            saved_memory_journal_id: None,
        }
    }

    pub fn step_count(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn snapshot(&self) -> BotLiveDemoRecording {
        BotLiveDemoRecording {
            recording_id: self.recording_id.clone(),
            title: self.title.clone(),
            started_at_ms: self.started_at_ms,
            updated_at_ms: self.updated_at_ms,
            steps: self.steps.clone(),
            replay_running: self.replay_running,
            last_replay_summary: self.last_replay_summary.clone(),
            saved_memory_journal_id: self.saved_memory_journal_id.clone(),
        }
    }

    pub fn clear(&mut self, now_ms: i64) {
        self.recording_id = format!("demo_{}", Uuid::new_v4().simple());
        self.started_at_ms = now_ms;
        self.updated_at_ms = now_ms;
        self.steps.clear();
        self.replay_running = false;
        self.last_replay_summary = None;
        self.saved_memory_journal_id = None;
    }

    pub fn set_replay_running(&mut self, running: bool, now_ms: i64) {
        self.replay_running = running;
        self.updated_at_ms = now_ms;
    }

    pub fn set_last_replay_summary(&mut self, summary: String, now_ms: i64) {
        self.last_replay_summary = Some(summary);
        self.updated_at_ms = now_ms;
    }

    pub fn set_saved_memory_journal_id(&mut self, journal_id: String, now_ms: i64) {
        self.saved_memory_journal_id = Some(journal_id);
        self.updated_at_ms = now_ms;
    }

    /// Records a grounded human pointer gesture (`Click` or `CircleRegion`) into
    /// the demonstration trace, returning `true` if a new step was appended.
    pub fn record_pointer_context(&mut self, ctx: &DeicticPointerContext) -> bool {
        let kind = match ctx.gesture {
            BotLivePointerGesture::Click => BotLiveDemoStepKind::Click,
            BotLivePointerGesture::CircleRegion => BotLiveDemoStepKind::CircleRegion,
            BotLivePointerGesture::Dwell | BotLivePointerGesture::TextSelection => return false,
        };

        if self.steps.len() >= BOT_LIVE_MAX_DEMO_STEPS {
            return false;
        }

        // Deduplicate accidental rapid repeats on the exact same target.
        if let Some(last) = self.steps.last()
            && last.kind == kind
            && ctx.captured_at_ms.saturating_sub(last.captured_at_ms) <= DEMO_CLICK_DEDUP_WINDOW_MS
        {
            let same_ref = ctx.element_ref.is_some() && last.element_ref == ctx.element_ref;
            let same_point = last.point.is_some_and(|(lx, ly)| {
                let dx = ctx.point.0 - lx;
                let dy = ctx.point.1 - ly;
                (dx * dx + dy * dy) <= 64.0
            });
            if same_ref || same_point {
                return false;
            }
        }

        let is_cred_app = ctx.app_id.as_deref().is_some_and(is_credential_application);
        let redacted = ctx.redacted || is_cred_app;

        let summary = if redacted {
            "[Redacted sensitive step]".to_string()
        } else {
            format_pointer_step_summary(kind, ctx)
        };

        let mut step = BotLiveDemoStep {
            index: (self.steps.len() + 1) as u32,
            kind,
            captured_at_ms: ctx.captured_at_ms,
            summary,
            app_id: ctx.app_id.clone(),
            window_id: ctx.window_id.clone(),
            ax_role: ctx.ax_role.clone(),
            ax_name: ctx.ax_name.clone(),
            element_ref: ctx.element_ref.clone(),
            point: Some(ctx.point),
            bounds: ctx.bounds,
            redacted,
        };
        step.sanitize();
        self.updated_at_ms = ctx.captured_at_ms;
        self.saved_memory_journal_id = None;
        self.steps.push(step);
        true
    }

    /// Records a coalesced non-sensitive keyboard activity marker (never stores
    /// raw characters or passwords).
    pub fn record_key_activity(
        &mut self,
        app_id: Option<String>,
        window_id: Option<String>,
        timestamp_ms: i64,
    ) -> bool {
        if self.steps.len() >= BOT_LIVE_MAX_DEMO_STEPS {
            return false;
        }
        if let Some(last) = self.steps.last()
            && last.kind == BotLiveDemoStepKind::KeyPress
            && timestamp_ms.saturating_sub(last.captured_at_ms) <= DEMO_KEY_COALESCE_WINDOW_MS
        {
            return false;
        }
        let redacted = app_id.as_deref().is_some_and(is_credential_application);
        let summary = if redacted {
            "[Redacted sensitive step]".to_string()
        } else if let Some(app) = app_id.as_deref().filter(|s| !s.trim().is_empty()) {
            format!("Keyboard input in {app}")
        } else {
            "Keyboard input".to_string()
        };
        let mut step = BotLiveDemoStep {
            index: (self.steps.len() + 1) as u32,
            kind: BotLiveDemoStepKind::KeyPress,
            captured_at_ms: timestamp_ms,
            summary,
            app_id,
            window_id,
            ax_role: None,
            ax_name: None,
            element_ref: None,
            point: None,
            bounds: None,
            redacted,
        };
        step.sanitize();
        self.updated_at_ms = timestamp_ms;
        self.saved_memory_journal_id = None;
        self.steps.push(step);
        true
    }

    /// Compiles safe, actionable replay steps prioritizing AX `element_ref`
    /// before logical coordinate fallback and skipping redacted steps.
    pub fn to_replay_steps(&self) -> Vec<DemoReplayStep> {
        let mut out = Vec::new();
        for step in &self.steps {
            if step.redacted {
                continue;
            }
            if step.kind != BotLiveDemoStepKind::Click {
                continue;
            }
            let app_id = step.app_id.clone().unwrap_or_default();
            let mut payload = json!({ "kind": "click" });
            if !app_id.is_empty() {
                payload["app_id"] = json!(app_id);
            }
            if let Some(win) = step.window_id.as_deref() {
                payload["window_id"] = json!(win);
            }
            if let Some(el_ref) = step.element_ref.as_deref().filter(|s| !s.trim().is_empty()) {
                payload["element_ref"] = json!(el_ref);
            } else if let Some((x, y)) = step.point {
                payload["x"] = json!(x);
                payload["y"] = json!(y);
            } else {
                continue;
            }
            out.push(DemoReplayStep {
                index: step.index,
                summary: step.summary.clone(),
                app_id,
                window_id: step.window_id.clone(),
                ax_role: step.ax_role.clone(),
                ax_name: step.ax_name.clone(),
                point: step.point,
                kind: "click",
                payload,
            });
        }
        out
    }

    /// Compiles the demonstration into clean, structured Markdown for Bot memory.
    pub fn to_memory_markdown(&self) -> String {
        let mut lines = Vec::with_capacity(self.steps.len() + 3);
        lines.push(format!("### {} ({} steps)", self.title, self.steps.len()));
        for step in &self.steps {
            if step.redacted {
                lines.push(format!("{}. [Redacted sensitive step]", step.index));
                continue;
            }
            let mut meta = Vec::new();
            if let Some(app) = step.app_id.as_deref().filter(|s| !s.trim().is_empty()) {
                meta.push(format!("app={app}"));
            }
            if let Some(role) = step.ax_role.as_deref().filter(|s| !s.trim().is_empty()) {
                meta.push(format!("role={role}"));
            }
            if let Some(el_ref) = step.element_ref.as_deref().filter(|s| !s.trim().is_empty()) {
                meta.push(format!("ref={el_ref}"));
            }
            if meta.is_empty() {
                lines.push(format!("{}. {}", step.index, step.summary));
            } else {
                lines.push(format!(
                    "{}. {} ({})",
                    step.index,
                    step.summary,
                    meta.join(", ")
                ));
            }
        }
        lines.join("\n")
    }
}

fn format_pointer_step_summary(kind: BotLiveDemoStepKind, ctx: &DeicticPointerContext) -> String {
    let verb = match kind {
        BotLiveDemoStepKind::Click => "Click",
        BotLiveDemoStepKind::CircleRegion => "Highlight",
        BotLiveDemoStepKind::KeyPress => "Type",
        BotLiveDemoStepKind::Note => "Note",
    };
    let target = ctx
        .ax_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            ctx.ax_role
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    let app = ctx
        .app_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match (target, app) {
        (Some(t), Some(a)) => format!("{verb} \"{t}\" in {a}"),
        (Some(t), None) => format!("{verb} \"{t}\""),
        (None, Some(a)) => format!("{verb} at ({:.0}, {:.0}) in {a}", ctx.point.0, ctx.point.1),
        (None, None) => format!("{verb} at ({:.0}, {:.0})", ctx.point.0, ctx.point.1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click_ctx(
        ts: i64,
        app: Option<&str>,
        name: Option<&str>,
        el_ref: Option<&str>,
        pt: (f64, f64),
        redacted: bool,
    ) -> DeicticPointerContext {
        DeicticPointerContext {
            gesture: BotLivePointerGesture::Click,
            captured_at_ms: ts,
            point: pt,
            bounds: None,
            app_id: app.map(str::to_string),
            window_id: Some("w1".to_string()),
            ax_role: Some("Button".to_string()),
            ax_name: name.map(str::to_string),
            element_ref: el_ref.map(str::to_string),
            selected_text_excerpt: None,
            redacted,
        }
    }

    #[test]
    fn demo_recorder_deduplicates_redacts_compiles_ax_first_and_formats_markdown() {
        let mut rec = DemoRecorder::new("Publish release", 1_000);

        // 1. Click with AX ref
        assert!(rec.record_pointer_context(&click_ctx(
            1_100,
            Some("browser"),
            Some("Publish"),
            Some("e1:4"),
            (400.0, 200.0),
            false,
        )));
        // Rapid duplicate within 250 ms ignored
        assert!(!rec.record_pointer_context(&click_ctx(
            1_200,
            Some("browser"),
            Some("Publish"),
            Some("e1:4"),
            (402.0, 201.0),
            false,
        )));

        // 2. Credential app step is redacted and excluded from replay
        assert!(rec.record_pointer_context(&click_ctx(
            1_600,
            Some("1Password"),
            Some("Vault Unlock"),
            Some("e2:1"),
            (100.0, 100.0),
            false,
        )));

        // 3. Coordinate-only click fallback
        assert!(rec.record_pointer_context(&click_ctx(
            2_100,
            Some("terminal"),
            None,
            None,
            (520.0, 340.0),
            false,
        )));

        assert_eq!(rec.step_count(), 3);
        let snap = rec.snapshot();
        assert!(snap.steps[1].redacted);
        assert!(snap.steps[1].ax_name.is_none());
        assert!(snap.steps[1].element_ref.is_none());

        // Replay skips redacted step, uses element_ref first on step 1, coordinates on step 3
        let replay = rec.to_replay_steps();
        assert_eq!(replay.len(), 2);
        assert_eq!(replay[0].payload["element_ref"], "e1:4");
        assert!(replay[0].payload.get("x").is_none());
        assert_eq!(replay[1].payload["x"], 520.0);
        assert_eq!(replay[1].payload["y"], 340.0);

        let md = rec.to_memory_markdown();
        assert!(md.contains("Publish release (3 steps)"));
        assert!(md.contains("ref=e1:4"));
        assert!(md.contains("[Redacted sensitive step]"));
        assert!(!md.contains("Vault Unlock"));
    }

    #[test]
    fn demo_recorder_enforces_max_step_cap_and_coalesces_keys() {
        let mut rec = DemoRecorder::new("Burst", 0);
        assert!(rec.record_key_activity(Some("editor".to_string()), None, 100));
        assert!(!rec.record_key_activity(Some("editor".to_string()), None, 500));
        assert!(rec.record_key_activity(Some("editor".to_string()), None, 1_100));
        assert_eq!(rec.step_count(), 2);

        for i in 0..50 {
            let ts = 2_000 + i * 400;
            let _ = rec.record_pointer_context(&click_ctx(
                ts,
                Some("app"),
                Some("Next"),
                Some(&format!("e:{i}")),
                (10.0 + i as f64 * 20.0, 10.0),
                false,
            ));
        }
        assert_eq!(rec.step_count(), BOT_LIVE_MAX_DEMO_STEPS);
    }
}
