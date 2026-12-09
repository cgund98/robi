//! The merge view: where a session's branch lands, and how.
//!
//! Two text fields, the target and the commit message, and three toggles on
//! control keys so they never clash with typing: `Ctrl-F` the start point of a
//! new branch, `Ctrl-S` the strategy, `Ctrl-R` whether the tree is removed when
//! the merge lands. The preview is the service's: a target typed here is read
//! after a short pause, at the generation it was typed at, so an answer for text
//! that has since changed is dropped.

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::{Modifier, Style};
use ratatui_textarea::{CursorMove, TextArea};
use robi_core::ids::SessionId;

use crate::agent::worktree::merge::{
    BranchOption, MergeOptions, MergePreview, MergeStatus, StartPoint, TargetStatus,
};
use crate::domain::chat_session::model::MergeStrategy;

/// Ticks between the last keystroke in the target field and the preview read.
/// Two ticks of 250 ms: long enough that typing a name reads it once.
pub const PREVIEW_DELAY_TICKS: u64 = 2;

/// Which field has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Target,
    Message,
}

/// The view's state.
#[derive(Debug)]
pub struct MergeView {
    pub session: SessionId,
    pub title: String,
    pub branch: String,
    target: TextArea<'static>,
    message: TextArea<'static>,
    /// The reader typed in the target field, so a preview does not fill it.
    target_edited: bool,
    /// The reader typed in the message field, so a preview does not replace it.
    message_edited: bool,
    pub field: Field,
    pub from: StartPoint,
    /// `None` until the reader cycles it: the preview's default stands.
    strategy: Option<MergeStrategy>,
    pub remove: bool,
    preview: Option<MergePreview>,
    /// The local branches, kept across previews so `Tab` works while one loads.
    branches: Vec<BranchOption>,
    /// Why the last preview or write failed.
    pub error: Option<String>,
    generation: u64,
    /// The tick at which the next preview read is due.
    due: Option<u64>,
    /// A start or a commit is in flight.
    pub busy: bool,
    /// The `Tab` cycle: the text it started from and the candidate shown.
    completing: Option<(String, usize)>,
}

fn field(placeholder: &str, text: &str) -> TextArea<'static> {
    let mut area = TextArea::new(vec![text.to_owned()]);
    area.set_cursor_line_style(Style::default());
    area.set_placeholder_text(placeholder);
    area.move_cursor(CursorMove::End);
    area
}

impl MergeView {
    /// A view on `session`, with `target` in the field when one was named.
    pub fn new(session: SessionId, title: &str, branch: &str, target: Option<String>) -> Self {
        let named = target.is_some();
        let mut view = Self {
            session,
            title: title.to_owned(),
            branch: branch.to_owned(),
            target: field(
                "the main checkout's branch",
                target.as_deref().unwrap_or(""),
            ),
            message: field("the commit message", ""),
            target_edited: named,
            message_edited: false,
            field: Field::Target,
            from: StartPoint::Host,
            strategy: None,
            remove: true,
            preview: None,
            branches: Vec::new(),
            error: None,
            generation: 0,
            due: None,
            busy: false,
            completing: None,
        };
        view.style_fields();
        view
    }

    /// Show the caret only in the field that has the keyboard.
    fn style_fields(&mut self) {
        let caret = Style::default().add_modifier(Modifier::REVERSED);
        let (on, off) = match self.field {
            Field::Target => (&mut self.target, &mut self.message),
            Field::Message => (&mut self.message, &mut self.target),
        };
        on.set_cursor_style(caret);
        off.set_cursor_style(Style::default());
    }

    pub fn target_field(&self) -> &TextArea<'static> {
        &self.target
    }

    pub fn message_field(&self) -> &TextArea<'static> {
        &self.message
    }

    /// The target as typed, trimmed. Empty means the host's branch.
    pub fn target(&self) -> String {
        self.target.lines().join("").trim().to_owned()
    }

    pub fn message(&self) -> String {
        self.message.lines().join("").trim().to_owned()
    }

    pub fn preview(&self) -> Option<&MergePreview> {
        self.preview.as_ref()
    }

    /// The preview, while it is about the target in the field.
    pub fn current_preview(&self) -> Option<&MergePreview> {
        let target = self.target();
        self.preview
            .as_ref()
            .filter(|preview| target.is_empty() || preview.target == target)
            .filter(|_| self.due.is_none())
    }

    pub fn strategy(&self) -> MergeStrategy {
        self.strategy
            .or(self.preview.as_ref().map(|preview| preview.strategy))
            .unwrap_or_default()
    }

    /// Move the keyboard to the other field.
    pub fn switch_field(&mut self) {
        self.field = match self.field {
            Field::Target => Field::Message,
            Field::Message => Field::Target,
        };
        self.completing = None;
        self.style_fields();
    }

    /// A key for the focused field. Returns whether the target text changed.
    pub fn input(&mut self, key: &KeyEvent) -> bool {
        self.completing = None;
        // One line each: a newline has nowhere to go.
        if matches!(key.code, KeyCode::Enter) {
            return false;
        }
        match self.field {
            Field::Target => {
                let before = self.target();
                self.target.input(*key);
                let changed = self.target() != before;
                self.target_edited |= changed;
                changed
            }
            Field::Message => {
                let before = self.message();
                self.message.input(*key);
                self.message_edited |= self.message() != before;
                false
            }
        }
    }

    /// Pasted text, flattened to one line. Returns whether the target changed.
    pub fn insert_text(&mut self, text: &str) -> bool {
        self.completing = None;
        match self.field {
            Field::Target => {
                self.target.insert_str(text);
                self.target_edited = true;
                true
            }
            Field::Message => {
                self.message.insert_str(text);
                self.message_edited = true;
                false
            }
        }
    }

    /// `Tab` in the target field: the next local branch that starts with what
    /// was typed. Returns whether the field changed.
    pub fn complete(&mut self) -> bool {
        if self.field != Field::Target {
            return false;
        }
        let (prefix, next) = match &self.completing {
            Some((prefix, index)) => (prefix.clone(), index + 1),
            None => (self.target(), 0),
        };
        let candidates: Vec<&str> = self
            .branches
            .iter()
            .map(|branch| branch.name.as_str())
            .filter(|name| name.starts_with(&prefix) && *name != self.branch)
            .collect();
        if candidates.is_empty() {
            return false;
        }
        let index = next % candidates.len();
        let name = candidates[index].to_owned();
        self.target = field("the main checkout's branch", &name);
        self.style_fields();
        self.target_edited = true;
        self.completing = Some((prefix, index));
        true
    }

    /// `Ctrl-F`: a new branch starts from the host's branch or the session's base.
    pub fn toggle_from(&mut self) {
        self.from = match self.from {
            StartPoint::Host => StartPoint::Base,
            StartPoint::Base => StartPoint::Host,
        };
    }

    /// `Ctrl-S`: merge, squash, rebase.
    pub fn cycle_strategy(&mut self) {
        self.strategy = Some(match self.strategy() {
            MergeStrategy::Merge => MergeStrategy::Squash,
            MergeStrategy::Squash => MergeStrategy::Rebase,
            MergeStrategy::Rebase => MergeStrategy::Merge,
        });
    }

    /// `Ctrl-R`: remove the tree when the merge lands, or keep it.
    pub fn toggle_remove(&mut self) {
        self.remove = !self.remove;
    }

    /// Ask for a preview `delay` ticks after `now`.
    pub fn schedule(&mut self, now: u64, delay: u64) {
        self.due = Some(now + delay);
    }

    /// Whether a preview is waiting to be read.
    pub fn pending(&self) -> bool {
        self.due.is_some()
    }

    /// The preview read due at `now`, as `(target, from, generation)`.
    pub fn take_due(&mut self, now: u64) -> Option<(Option<String>, StartPoint, u64)> {
        let due = self.due?;
        if now < due {
            return None;
        }
        self.due = None;
        self.generation += 1;
        let target = self.target();
        Some((
            (!target.is_empty()).then_some(target),
            self.from,
            self.generation,
        ))
    }

    /// Keep a preview read at the current generation.
    pub fn set_preview(&mut self, generation: u64, preview: MergePreview) -> bool {
        if generation != self.generation {
            return false;
        }
        self.error = None;
        if !self.target_edited && self.target().is_empty() && !preview.target.is_empty() {
            // The host's branch, which the field names once it is known.
            self.target = field("the main checkout's branch", &preview.target);
            self.style_fields();
        }
        if !self.message_edited {
            self.message = field("the commit message", &preview.message);
            self.style_fields();
        }
        if !preview.branches.is_empty() {
            self.branches = preview.branches.clone();
        }
        self.preview = Some(preview);
        true
    }

    pub fn preview_failed(&mut self, generation: u64, message: String) {
        if generation == self.generation {
            self.error = Some(message);
        }
    }

    /// The commit message a merge or a commit uses: the field, or the
    /// preview's default when it is empty.
    pub fn commit_message(&self) -> String {
        let typed = self.message();
        if typed.is_empty() {
            self.preview
                .as_ref()
                .map(|preview| preview.message.clone())
                .unwrap_or_default()
        } else {
            typed
        }
    }

    /// Why `Enter` cannot merge now, or the options it would send.
    pub fn options(&self) -> Result<MergeOptions, String> {
        if self.busy {
            return Err("the merge is already running".to_owned());
        }
        let Some(preview) = self.current_preview() else {
            return Err("wait for the preview".to_owned());
        };
        if let Some(reason) = &preview.unavailable {
            return Err(reason.clone());
        }
        if let TargetStatus::Refused(reason) = &preview.target_status {
            return Err(reason.clone());
        }
        if preview.target.is_empty() {
            return Err("name a branch to merge into".to_owned());
        }
        if !preview.tree_dirty.is_empty() {
            return Err("commit the uncommitted files first (Ctrl-K)".to_owned());
        }
        Ok(MergeOptions {
            target: Some(preview.target.clone()),
            from: self.from,
            strategy: self.strategy(),
            message: Some(self.commit_message()).filter(|message| !message.is_empty()),
            remove: self.remove,
        })
    }
}

/// The target's status line: `main · checked out in the main checkout`.
pub fn target_line(preview: &MergePreview) -> String {
    match &preview.target_status {
        TargetStatus::Host => format!("{} \u{b7} checked out in the main checkout", preview.target),
        TargetStatus::Existing => format!("{} \u{b7} exists, not checked out", preview.target),
        TargetStatus::New => format!("{} \u{b7} new branch", preview.target),
        TargetStatus::Refused(reason) => format!("refused: {reason}"),
    }
}

/// The start point line for a new branch: the one chosen, and the other.
pub fn from_line(preview: &MergePreview, from: StartPoint) -> String {
    let host = preview
        .host_branch
        .clone()
        .unwrap_or_else(|| "the main checkout's HEAD".to_owned());
    let chosen = preview.from_label.clone().unwrap_or_else(|| match from {
        StartPoint::Host => host.clone(),
        StartPoint::Base => preview.base_label.clone(),
    });
    match from {
        StartPoint::Host => format!(
            "{chosen} (the main checkout) \u{b7} or {}",
            preview.base_label
        ),
        StartPoint::Base => format!("{chosen} (this session's base) \u{b7} or {host}"),
    }
}

/// `3 commits · 5 files · no conflicts`.
pub fn summary_line(preview: &MergePreview) -> String {
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let mut parts = vec![
        plural(preview.commits, "commit", "commits"),
        plural(preview.files, "file", "files"),
    ];
    parts.push(if preview.conflicts.is_empty() {
        "no conflicts".to_owned()
    } else {
        format!(
            "{} \u{2014} resolved in the tree after Enter",
            plural(preview.conflicts.len(), "conflict", "conflicts")
        )
    });
    if preview.has_check {
        parts.push("runs the merge check first".to_owned());
    }
    parts.join(" \u{b7} ")
}

/// The notice a landed merge leaves: the target, the short commit, the push.
pub fn merged_notice(status: &MergeStatus) -> Option<String> {
    let MergeStatus::Merged {
        target,
        commit,
        push,
        removed,
    } = status
    else {
        return None;
    };
    let short: String = commit.chars().take(7).collect();
    let mut text = format!("merged into {target} at {short}");
    if *removed {
        text.push_str("; worktree removed");
    }
    if let Some(push) = push {
        text.push_str(&format!("; push it with `{push}`"));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(target: &str, status: TargetStatus) -> MergePreview {
        MergePreview {
            unavailable: None,
            session_branch: "robi/fix-0193ab12".into(),
            host_branch: Some("main".into()),
            target: target.into(),
            target_status: status,
            checked_out_at: None,
            from_label: None,
            base_label: "origin/main at 4f1c2ab".into(),
            branches: vec![
                BranchOption {
                    name: "main".into(),
                    checked_out_at: Some("/w".into()),
                    is_host: true,
                },
                BranchOption {
                    name: "release/1.4".into(),
                    checked_out_at: None,
                    is_host: false,
                },
                BranchOption {
                    name: "robi/fix-0193ab12".into(),
                    checked_out_at: None,
                    is_host: false,
                },
            ],
            conflicts: Vec::new(),
            files: 5,
            commits: 3,
            tree_dirty: Vec::new(),
            host_dirty: Vec::new(),
            strategy: MergeStrategy::Merge,
            message: "Fix the login".into(),
            has_check: false,
            status: MergeStatus::Idle,
        }
    }

    fn view() -> MergeView {
        MergeView::new(SessionId::new(), "fix", "robi/fix-0193ab12", None)
    }

    #[test]
    fn the_first_preview_names_the_host_branch_and_the_message() {
        let mut view = view();
        view.schedule(0, 0);
        let (target, _, generation) = view.take_due(0).unwrap();
        assert_eq!(target, None, "an empty field asks for the host's branch");
        assert!(view.set_preview(generation, preview("main", TargetStatus::Host)));
        assert_eq!(view.target(), "main");
        assert_eq!(view.message(), "Fix the login");
        assert!(view.options().is_ok());
    }

    #[test]
    fn a_stale_preview_is_dropped() {
        let mut view = view();
        view.schedule(0, 0);
        let (_, _, old) = view.take_due(0).unwrap();
        view.schedule(1, 0);
        let (_, _, new) = view.take_due(1).unwrap();
        assert!(!view.set_preview(old, preview("main", TargetStatus::Host)));
        assert!(view.set_preview(new, preview("main", TargetStatus::Host)));
    }

    #[test]
    fn tab_cycles_the_branches_that_match_and_skips_the_sessions_own() {
        let mut view = view();
        view.schedule(0, 0);
        let (_, _, generation) = view.take_due(0).unwrap();
        view.set_preview(generation, preview("main", TargetStatus::Host));
        view.target = field("", "r");
        assert!(view.complete());
        assert_eq!(view.target(), "release/1.4");
        assert!(view.complete(), "one match cycles to itself");
        assert_eq!(view.target(), "release/1.4");
    }

    #[test]
    fn the_toggles_cycle_and_a_refusal_blocks_enter() {
        let mut view = view();
        assert_eq!(
            view.strategy(),
            MergeStrategy::Rebase,
            "rebase is the default"
        );
        view.cycle_strategy();
        assert_eq!(view.strategy(), MergeStrategy::Merge);
        view.cycle_strategy();
        assert_eq!(view.strategy(), MergeStrategy::Squash);
        view.cycle_strategy();
        assert_eq!(view.strategy(), MergeStrategy::Rebase);
        assert!(view.remove);
        view.toggle_remove();
        assert!(!view.remove);
        view.toggle_from();
        assert_eq!(view.from, StartPoint::Base);

        view.schedule(0, 0);
        let (_, _, generation) = view.take_due(0).unwrap();
        view.set_preview(
            generation,
            preview("main", TargetStatus::Refused("no".into())),
        );
        assert_eq!(view.options(), Err("no".to_owned()));
    }

    #[test]
    fn a_landed_merge_names_the_short_commit_and_the_push() {
        let status = MergeStatus::Merged {
            target: "feature/x".into(),
            commit: "4f1c2ab9e0".into(),
            push: Some("git push -u origin feature/x".into()),
            removed: true,
        };
        assert_eq!(
            merged_notice(&status).unwrap(),
            "merged into feature/x at 4f1c2ab; worktree removed; \
             push it with `git push -u origin feature/x`"
        );
    }
}
