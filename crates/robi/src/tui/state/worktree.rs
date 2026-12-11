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

use crate::agent::worktree::merge::MergeStatus;
use crate::agent::worktree::Detail;
use crate::domain::chat_session::model::{MergeRequest, SetupPhase, Worktree, WorktreeState};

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
    /// Where each running merge stands, as the last read or step reported it.
    merges: HashMap<SessionId, MergeStatus>,
    /// The conflicted file the merge card's keys act on.
    merge_selected: usize,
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
        let mut merging = Vec::new();
        for (id, worktree) in rows {
            if worktree.is_some_and(|worktree| worktree.merge.is_some()) {
                merging.push(id);
            }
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
        self.merges.retain(|id, _| merging.contains(id));
    }

    /// Keep a merge status. A read that says `integrated` does not hide a
    /// refusal from the main checkout: only a step reports that one, and it
    /// still stands until the next step.
    pub fn set_merge(&mut self, session: SessionId, status: MergeStatus) {
        let keep = matches!(status, MergeStatus::Integrated)
            && matches!(
                self.merges.get(&session),
                Some(MergeStatus::HostBlocked { .. })
            );
        if !keep {
            self.merges.insert(session, status);
        }
        self.clamp_merge_selection(session);
    }

    pub fn clear_merge(&mut self, session: SessionId) {
        self.merges.remove(&session);
        self.merge_selected = 0;
    }

    pub fn merge(&self, session: SessionId) -> Option<&MergeStatus> {
        self.merges.get(&session)
    }

    pub fn merge_selected(&self) -> usize {
        self.merge_selected
    }

    /// Move the card's file selection, clamped to the conflicted files.
    pub fn select_merge_file(&mut self, session: SessionId, delta: isize) {
        let files = conflicted(self.merges.get(&session)).len();
        if files == 0 {
            self.merge_selected = 0;
            return;
        }
        self.merge_selected =
            (self.merge_selected as isize + delta).clamp(0, files as isize - 1) as usize;
    }

    /// The conflicted file under the card's selection.
    pub fn selected_conflict(&self, session: SessionId) -> Option<&str> {
        conflicted(self.merges.get(&session))
            .get(self.merge_selected)
            .map(String::as_str)
    }

    fn clamp_merge_selection(&mut self, session: SessionId) {
        let files = conflicted(self.merges.get(&session)).len();
        if self.merge_selected >= files {
            self.merge_selected = files.saturating_sub(1);
        }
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

/// Whether the tree being made existed before and is being made again.
fn recreating(worktree: &Worktree) -> bool {
    worktree.message.as_deref() == Some(crate::agent::worktree::service::RECREATING)
}

/// The status strip's line while a session's worktree is being made:
/// `Setting up worktree · 0:42`. The phase and the command are the
/// transcript's setup card; the strip keeps the clock, as it does for a turn.
pub fn status_line(worktree: &Worktree, step: Option<&Step>, now: DateTime<Utc>) -> String {
    let mut parts = vec![if recreating(worktree) {
        "Recreating worktree".to_owned()
    } else {
        "Setting up worktree".to_owned()
    }];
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
            "{} \u{b7} {}",
            if recreating(worktree) {
                "Recreating worktree"
            } else {
                "Running worktree setup"
            },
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
    /// A merge is running in the tree: conflicts, a failed check, a refusal
    /// from the main checkout, or a result waiting to land.
    Merge,
}

pub fn card(worktree: Option<&Worktree>) -> Option<Card> {
    let worktree = worktree?;
    if worktree.merge.is_some() && worktree.state.holds_a_worktree() {
        return Some(Card::Merge);
    }
    match worktree.state {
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

fn conflicted(status: Option<&MergeStatus>) -> &[String] {
    match status {
        Some(MergeStatus::Conflicted { files, .. }) => files,
        _ => &[],
    }
}

/// The merge card's lines, for the status the last read or step reported.
///
/// `selected` is the conflicted file the keys act on; it is marked with `›`.
pub fn merge_lines(
    request: &MergeRequest,
    status: Option<&MergeStatus>,
    selected: usize,
    tree: &str,
) -> Vec<CardLine> {
    let target = &request.target;
    let mut lines = Vec::new();
    match status {
        Some(MergeStatus::Conflicted { files, rebase }) => {
            let mut title = if request.is_sync() {
                format!("Sync conflict \u{b7} onto {target}")
            } else {
                format!("Merge conflict \u{b7} into {target}")
            };
            if let Some((step, total)) = rebase {
                title.push_str(&format!(" \u{b7} commit {step} of {total}"));
            }
            lines.push(CardLine::Title(title));
            if files.is_empty() {
                lines.push(CardLine::Output(
                    "no file is still conflicted; c finishes the merge".to_owned(),
                ));
            }
            for (index, file) in files.iter().enumerate() {
                let mark = if index == selected { "\u{203a} " } else { "  " };
                lines.push(CardLine::Output(format!("{mark}{file}")));
            }
            lines.push(CardLine::Field("tree", tree.to_owned()));
            lines.push(CardLine::Keys(if request.is_sync() {
                "a ask the agent \u{b7} c continue \u{b7} o keep the session's \u{b7} \
                 t keep the base's \u{b7} x abort"
                    .to_owned()
            } else {
                "a ask the agent \u{b7} c continue \u{b7} o keep the session's \u{b7} \
                 t keep the target's \u{b7} x abort"
                    .to_owned()
            }));
        }
        Some(MergeStatus::CheckFailed { message }) => {
            lines.push(CardLine::Title(format!(
                "Merge check failed \u{b7} into {target}"
            )));
            for row in message.lines() {
                lines.push(CardLine::Output(row.to_owned()));
            }
            lines.push(CardLine::Keys(
                "a ask the agent to fix \u{b7} c check again \u{b7} l land anyway \u{b7} x abort"
                    .to_owned(),
            ));
        }
        Some(MergeStatus::HostBlocked { message, files }) => {
            lines.push(CardLine::Title(format!(
                "The main checkout blocks the merge \u{b7} into {target}"
            )));
            for row in message.lines() {
                lines.push(CardLine::Output(row.to_owned()));
            }
            for file in files {
                lines.push(CardLine::Output(format!("  {file}")));
            }
            lines.push(CardLine::Keys("c continue \u{b7} x abort".to_owned()));
        }
        Some(MergeStatus::Integrated) => {
            lines.push(CardLine::Title(format!("Ready to land on {target}")));
            lines.push(CardLine::Output(format!(
                "{target} is merged into the tree; continue lands it"
            )));
            lines.push(CardLine::Keys("c continue \u{b7} x abort".to_owned()));
        }
        Some(MergeStatus::Merged { .. })
        | Some(MergeStatus::Synced { .. })
        | Some(MergeStatus::Idle)
        | None => {
            lines.push(CardLine::Title(format!("Merging into {target}")));
            lines.push(CardLine::Field(
                "",
                "reading the merge state\u{2026}".to_owned(),
            ));
            lines.push(CardLine::Keys("x abort".to_owned()));
        }
    }
    cap_merge(lines, selected)
}

/// Keep the title, the keys, and the rows around the selection.
fn cap_merge(lines: Vec<CardLine>, selected: usize) -> Vec<CardLine> {
    if lines.len() <= MAX_CARD_ROWS {
        return lines;
    }
    let mut lines = lines;
    let title = lines.remove(0);
    let keys = lines.pop();
    let room = MAX_CARD_ROWS - 2;
    let start = selected.saturating_sub(room / 2).min(lines.len() - room);
    let mut out = vec![title];
    out.extend(lines.into_iter().skip(start).take(room));
    out.extend(keys);
    out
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
            merge: None,
            branch_source: Default::default(),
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
    fn a_tree_made_again_says_it_is_recreating() {
        let mut row = worktree(WorktreeState::Preparing, Some(SetupPhase::Create));
        row.message = Some(crate::agent::worktree::service::RECREATING.to_owned());
        assert_eq!(
            setup_item(&row, None).unwrap().heading,
            "Recreating worktree \u{b7} creating the worktree"
        );
        row.message = None;
        assert_eq!(
            setup_item(&row, None).unwrap().heading,
            "Running worktree setup \u{b7} creating the worktree"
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
