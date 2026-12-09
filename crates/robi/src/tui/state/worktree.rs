//! What the terminal shows about a session's worktree while it is made.
//!
//! The row carries the state, the phase, the phase's start time, and the
//! message. The command that is running now arrives only on
//! `robi.session.v1.worktree` frames, so it is kept here per session and
//! dropped once the session leaves `preparing`.
//!
//! Everything that turns those into text is a pure function of the row, the
//! last step, and the clock the app passes in, so a test can pin all three.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use robi_core::ids::SessionId;
use serde_json::Value;

use crate::agent::worktree::Detail;
use crate::domain::chat_session::model::{SetupPhase, Worktree, WorktreeState};

/// The tallest the card may be. A long failure keeps its last lines, which is
/// where a tool prints the error.
pub const MAX_CARD_ROWS: usize = 14;

/// One step a build announced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub phase: String,
    pub command: String,
    pub index: usize,
    pub total: usize,
    pub started_at: DateTime<Utc>,
}

/// The steps in flight and the cards' details, per session.
#[derive(Debug, Default)]
pub struct WorktreeView {
    steps: HashMap<SessionId, Step>,
    details: HashMap<SessionId, Detail>,
    /// The last clock reading, taken on each tick. The view never reads the
    /// clock itself.
    now: Option<DateTime<Utc>>,
}

impl WorktreeView {
    /// Keep the step a `robi.session.v1.worktree` frame carried.
    pub fn record(&mut self, data: &Value) {
        let Some(session) = data
            .get("session_id")
            .and_then(Value::as_str)
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
            .map(SessionId::from_uuid)
        else {
            return;
        };
        let text = |key: &str| {
            data.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let count = |key: &str| data.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
        let started_at = DateTime::parse_from_rfc3339(&text("started_at"))
            .map(|time| time.with_timezone(&Utc))
            .unwrap_or_else(|_| Utc::now());
        self.steps.insert(
            session,
            Step {
                phase: text("phase"),
                command: text("command"),
                index: count("index"),
                total: count("total"),
                started_at,
            },
        );
    }

    /// Drop the steps of sessions that are no longer being prepared, and the
    /// details of sessions whose card has gone.
    pub fn reconcile<'a>(&mut self, rows: impl Iterator<Item = (SessionId, Option<&'a Worktree>)>) {
        let mut preparing = Vec::new();
        let mut carded = Vec::new();
        for (id, worktree) in rows {
            match worktree.map(|worktree| worktree.state) {
                Some(WorktreeState::Preparing) => preparing.push(id),
                Some(WorktreeState::AwaitingSetup) | Some(WorktreeState::SetupFailed) => {
                    carded.push(id)
                }
                _ => {}
            }
        }
        self.steps.retain(|id, _| preparing.contains(id));
        self.details.retain(|id, _| carded.contains(id));
    }

    pub fn step(&self, session: SessionId) -> Option<&Step> {
        self.steps.get(&session)
    }

    pub fn set_detail(&mut self, session: SessionId, detail: Detail) {
        self.details.insert(session, detail);
    }

    pub fn detail(&self, session: SessionId) -> Option<&Detail> {
        self.details.get(&session)
    }

    /// Whether the card for this session has its detail for the state it is in.
    pub fn has_detail_for(&self, session: SessionId, state: WorktreeState) -> bool {
        self.details
            .get(&session)
            .is_some_and(|detail| detail.worktree.state == state)
    }

    pub fn tick(&mut self, now: DateTime<Utc>) {
        self.now = Some(now);
    }

    pub fn now(&self) -> DateTime<Utc> {
        self.now.unwrap_or_else(Utc::now)
    }
}

/// How a phase reads in a sentence.
pub fn phase_label(phase: Option<SetupPhase>) -> &'static str {
    match phase {
        Some(SetupPhase::Create) | None => "creating the worktree",
        Some(SetupPhase::Host) => "host setup",
        Some(SetupPhase::Sandbox) => "sandbox setup",
    }
}

/// `0:42`, `12:05`, `1:02:03`.
pub fn elapsed(from: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let seconds = (now - from).num_seconds().max(0);
    let (hours, minutes, seconds) = (seconds / 3600, (seconds / 60) % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The step to show for a row, when it belongs to the phase the row is in: a
/// frame from the phase before can arrive after the row moved on.
fn current_step<'a>(worktree: &Worktree, step: Option<&'a Step>) -> Option<&'a Step> {
    let phase = worktree.setup_phase.map(SetupPhase::as_str);
    step.filter(|step| Some(step.phase.as_str()) == phase)
}

/// The status strip's line while a session's worktree is being made:
/// `Setting up worktree · 0:42`. The phase and the command are the
/// transcript's setup card; the strip keeps the clock, as it does for a turn.
pub fn status_line(worktree: &Worktree, step: Option<&Step>, now: DateTime<Utc>) -> String {
    let mut parts = vec!["Setting up worktree".to_owned()];
    let from = worktree
        .phase_started_at
        .or_else(|| current_step(worktree, step).map(|step| step.started_at));
    if let Some(from) = from {
        parts.push(elapsed(from, now));
    }
    parts.join(" \u{b7} ")
}

/// The transcript's card while a session's worktree is being made: what runs
/// now, under the instruction that waits for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupItem {
    /// `Running worktree setup · host setup`.
    pub heading: String,
    /// The command running now, `None` until its frame arrives.
    pub command: Option<String>,
    /// `(1/2)` when the phase runs more than one command.
    pub count: Option<String>,
}

pub fn setup_item(worktree: &Worktree, step: Option<&Step>) -> Option<SetupItem> {
    if worktree.state != WorktreeState::Preparing {
        return None;
    }
    let step = current_step(worktree, step);
    Some(SetupItem {
        heading: format!(
            "Running worktree setup \u{b7} {}",
            phase_label(worktree.setup_phase)
        ),
        command: step.map(|step| step.command.clone()),
        count: step
            .filter(|step| step.total > 1)
            .map(|step| format!("({}/{})", step.index, step.total)),
    })
}

/// Which card replaces the composer, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    Approval,
    Failed,
}

pub fn card(worktree: Option<&Worktree>) -> Option<Card> {
    match worktree?.state {
        WorktreeState::AwaitingSetup => Some(Card::Approval),
        WorktreeState::SetupFailed => Some(Card::Failed),
        _ => None,
    }
}

/// One line of a card, and how it is styled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardLine {
    Title(String),
    /// A label column and its text: `include  config/dev.toml`.
    Field(&'static str, String),
    /// A host command or the warning about it.
    Warning(String),
    Command(String),
    /// The failure text, one line per row.
    Output(String),
    Keys(String),
}

/// The approval card's lines. Without the detail yet, a line saying so.
pub fn approval_lines(detail: Option<&Detail>) -> Vec<CardLine> {
    let mut lines = vec![CardLine::Title(
        "Worktree setup needs your approval".to_owned(),
    )];
    let Some(detail) = detail else {
        lines.push(CardLine::Field(
            "",
            "reading .robi/sandbox.toml\u{2026}".to_owned(),
        ));
        lines.push(CardLine::Keys(
            "a approve and run \u{b7} s skip for this session".to_owned(),
        ));
        return lines;
    };
    if !detail.include.is_empty() {
        lines.push(CardLine::Field("include", detail.include.join(", ")));
    }
    if detail.host_setup {
        if detail.host_setup_enabled {
            lines.push(CardLine::Warning(
                "host     runs on your machine, as you, outside the sandbox".to_owned(),
            ));
            for command in &detail.host_commands {
                lines.push(CardLine::Command(command.clone()));
            }
            if !detail.host_teardown.is_empty() {
                lines.push(CardLine::Field("teardown", detail.host_teardown.join("; ")));
            }
        } else {
            lines.push(CardLine::Field(
                "host",
                "skipped: worktree_host_setup is off on this machine".to_owned(),
            ));
        }
    }
    if detail.sandbox_setup {
        lines.push(CardLine::Field(
            "sandbox",
            format!(
                "network {}",
                detail.sandbox_network.as_deref().unwrap_or("unrestricted")
            ),
        ));
        for command in &detail.sandbox_commands {
            lines.push(CardLine::Command(command.clone()));
        }
    }
    lines.push(CardLine::Keys(
        "a approve and run \u{b7} s skip for this session".to_owned(),
    ));
    cap(lines)
}

/// The failure card's lines: the phase, the message as stored, the log path.
pub fn failure_lines(worktree: &Worktree, log_path: Option<&str>) -> Vec<CardLine> {
    let mut lines = vec![CardLine::Title(format!(
        "Worktree setup failed \u{b7} {}",
        phase_label(worktree.setup_phase)
    ))];
    let message = worktree
        .message
        .as_deref()
        .unwrap_or("the setup failed without a message; see the log");
    for row in message.lines() {
        lines.push(CardLine::Output(row.to_owned()));
    }
    let log = log_path.map(str::to_owned).or_else(|| {
        (!worktree.path.is_empty()).then(|| {
            crate::agent::worktree::paths::log_path(std::path::Path::new(&worktree.path))
                .display()
                .to_string()
        })
    });
    if let Some(log) = log {
        lines.push(CardLine::Field("log", log));
    }
    // Nothing to continue in when the tree itself was not made.
    let made = worktree.setup_phase != Some(SetupPhase::Create)
        || (!worktree.path.is_empty() && std::path::Path::new(&worktree.path).is_dir());
    lines.push(CardLine::Keys(if made {
        "r retry \u{b7} c continue without setup".to_owned()
    } else {
        "r retry".to_owned()
    }));
    cap(lines)
}

/// Keep the title and the last lines, so the keys and the end of the output
/// stay on screen.
fn cap(mut lines: Vec<CardLine>) -> Vec<CardLine> {
    if lines.len() <= MAX_CARD_ROWS {
        return lines;
    }
    let title = lines.remove(0);
    let keep = MAX_CARD_ROWS - 2;
    let tail = lines.split_off(lines.len() - keep);
    let mut out = vec![title, CardLine::Output("\u{2026}".to_owned())];
    out.extend(tail);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(state: WorktreeState, phase: Option<SetupPhase>) -> Worktree {
        Worktree {
            path: "/work/app/.robi/worktrees/0193ab12".into(),
            branch: "robi/0193ab12".into(),
            base: "0".repeat(40),
            base_ref: "HEAD".into(),
            state,
            setup_phase: phase,
            message: None,
            phase_started_at: Some(at("2026-12-08T10:00:00Z")),
        }
    }

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn sandbox_step(phase: &str) -> Step {
        Step {
            phase: phase.into(),
            command: "pnpm install --frozen-lockfile".into(),
            index: 1,
            total: 2,
            started_at: at("2026-12-08T10:00:30Z"),
        }
    }

    #[test]
    fn the_status_line_keeps_the_clock() {
        let row = worktree(WorktreeState::Preparing, Some(SetupPhase::Sandbox));
        assert_eq!(
            status_line(
                &row,
                Some(&sandbox_step("sandbox")),
                at("2026-12-08T10:00:42Z")
            ),
            "Setting up worktree \u{b7} 0:42"
        );
    }

    #[test]
    fn the_setup_item_names_the_phase_and_the_running_command() {
        let row = worktree(WorktreeState::Preparing, Some(SetupPhase::Sandbox));
        assert_eq!(
            setup_item(&row, Some(&sandbox_step("sandbox"))),
            Some(SetupItem {
                heading: "Running worktree setup \u{b7} sandbox setup".into(),
                command: Some("pnpm install --frozen-lockfile".into()),
                count: Some("(1/2)".into()),
            })
        );
        let ready = worktree(WorktreeState::Ready, None);
        assert_eq!(
            setup_item(&ready, None),
            None,
            "only while it is being made"
        );
    }

    #[test]
    fn a_step_from_an_earlier_phase_is_not_shown() {
        let row = worktree(WorktreeState::Preparing, Some(SetupPhase::Sandbox));
        let item = setup_item(&row, Some(&sandbox_step("host"))).unwrap();
        assert_eq!(item.command, None);
        assert_eq!(item.count, None);
    }

    #[test]
    fn a_long_failure_keeps_its_last_lines_and_the_keys() {
        let mut row = worktree(WorktreeState::SetupFailed, Some(SetupPhase::Sandbox));
        let output: Vec<String> = (1..=30).map(|line| format!("line {line}")).collect();
        row.message = Some(format!("`make` exited with 2\n\n{}", output.join("\n")));
        let lines = failure_lines(&row, Some("/work/app/.robi/worktrees/0193ab12.log"));
        assert_eq!(lines.len(), MAX_CARD_ROWS);
        assert!(matches!(&lines[0], CardLine::Title(title) if title.ends_with("sandbox setup")));
        assert_eq!(lines[1], CardLine::Output("\u{2026}".into()));
        assert!(lines.contains(&CardLine::Output("line 30".into())));
        assert_eq!(
            lines.last(),
            Some(&CardLine::Keys(
                "r retry \u{b7} c continue without setup".into()
            ))
        );
    }

    #[test]
    fn a_tree_that_was_never_made_offers_only_retry() {
        let mut row = worktree(WorktreeState::SetupFailed, Some(SetupPhase::Create));
        row.path = "/nowhere/.robi/worktrees/0193ab12".into();
        row.message = Some("git worktree add: fatal".into());
        let lines = failure_lines(&row, None);
        assert_eq!(lines.last(), Some(&CardLine::Keys("r retry".into())));
    }
}
