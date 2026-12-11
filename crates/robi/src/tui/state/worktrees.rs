//! The worktrees view: every session tree in the workspace, then the leftover
//! directories, with open, merge, and remove.
//!
//! A dedicated view, shaped like the workspaces view: a title row, the list, a
//! hint row. It has no filter, so a letter is a key: `m` merge, `x` remove, `y`
//! the path. Everything the rows say is a pure function of the list the service
//! returned and the clock the app passes in, so a test pins both.

use chrono::{DateTime, Utc};
use robi_core::ids::{SessionId, WorkspaceId};

use crate::agent::worktree::{Orphan, WorktreeEntry, WorktreeList};
use crate::domain::chat_session::model::WorktreeState;

/// One selectable row: a session's tree, or a leftover directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row<'a> {
    Entry(&'a WorktreeEntry),
    Orphan(&'a Orphan),
}

/// The view's own state: the list as last read and the row the keys act on.
#[derive(Debug, Default)]
pub struct WorktreesView {
    pub selected: usize,
    list: Option<WorktreeList>,
    workspace: Option<WorkspaceId>,
    generation: u64,
}

impl WorktreesView {
    /// Open on the first row. A list read for another workspace is dropped, so
    /// the rows are never the last workspace's while the new read is in flight.
    pub fn open(&mut self, workspace: WorkspaceId) {
        if self.workspace != Some(workspace) {
            self.list = None;
        }
        self.workspace = Some(workspace);
        self.selected = 0;
    }

    /// The generation the next list read belongs to.
    pub fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    /// Keep a list read, unless a newer one was issued or the workspace moved.
    pub fn set(&mut self, workspace: WorkspaceId, generation: u64, list: WorktreeList) -> bool {
        if Some(workspace) != self.workspace || generation != self.generation {
            return false;
        }
        self.list = Some(list);
        self.reconcile();
        true
    }

    pub fn list(&self) -> Option<&WorktreeList> {
        self.list.as_ref()
    }

    pub fn workspace(&self) -> Option<WorkspaceId> {
        self.workspace
    }

    /// The sessions' trees first, then the leftovers.
    pub fn rows(&self) -> Vec<Row<'_>> {
        let Some(list) = &self.list else {
            return Vec::new();
        };
        list.entries
            .iter()
            .map(Row::Entry)
            .chain(list.orphans.iter().map(Row::Orphan))
            .collect()
    }

    pub fn selected_row(&self) -> Option<Row<'_>> {
        self.rows().get(self.selected).copied()
    }

    pub fn select(&mut self, delta: isize) {
        let rows = self.rows().len();
        if rows == 0 {
            self.selected = 0;
            return;
        }
        self.selected = (self.selected as isize + delta).clamp(0, rows as isize - 1) as usize;
    }

    /// Keep the selection inside a list that just changed under it.
    pub fn reconcile(&mut self) {
        let rows = self.rows().len();
        if rows == 0 {
            self.selected = 0;
        } else if self.selected >= rows {
            self.selected = rows - 1;
        }
    }
}

/// `5/8 worktrees`.
pub fn count_line(list: &WorktreeList) -> String {
    format!("{}/{} worktrees", list.used, list.max)
}

/// What the idle job will do, in one sentence.
pub fn idle_sentence(days: u32) -> String {
    match days {
        0 => "idle trees kept".to_owned(),
        1 => "idle trees removed after 1 day".to_owned(),
        days => format!("idle trees removed after {days} days"),
    }
}

/// `ready`, `setup failed`, `removed`.
pub fn state_label(state: WorktreeState) -> String {
    state.as_str().replace('_', " ")
}

/// The session and the words for a `robi.session.v1.cleanup` frame:
/// `removing the worktree (3/5)`.
pub fn cleanup_step(data: &serde_json::Value) -> Option<(SessionId, String)> {
    let session = uuid::Uuid::parse_str(data["session_id"].as_str()?).ok()?;
    let step = data["step"].as_str()?;
    let what = match (step, data["command"].as_str()) {
        ("teardown", Some(command)) => format!("running {command}"),
        ("stop", _) => "stopping the turn".to_owned(),
        ("snapshot", _) => "saving uncommitted work".to_owned(),
        ("remove_tree", _) => "removing the worktree".to_owned(),
        ("branch", _) => "cleaning up the branch".to_owned(),
        ("sandbox", _) => "stopping the sandbox".to_owned(),
        ("data", _) => "removing chat data".to_owned(),
        (other, _) => other.to_owned(),
    };
    let index = data["index"].as_u64().unwrap_or(0);
    let total = data["total"].as_u64().unwrap_or(0);
    Some((
        SessionId::from_uuid(session),
        format!("{what} ({index}/{total})"),
    ))
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Whole days from `from` to `now`, never negative.
fn days_since(from: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    (now - from).num_days().max(0)
}

/// Whole days from `now` to `at`, rounded up, never negative.
fn days_until(at: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    let seconds = (at - now).num_seconds().max(0);
    (seconds + 86_399) / 86_400
}

/// The second line of an entry: how long it has been idle, when the job will
/// remove it, and what is on the branch.
///
/// `idle 3 days · removed in 11 days · +3 commits · 4 uncommitted · 12 behind main`.
pub fn facts(entry: &WorktreeEntry, host_branch: Option<&str>, now: DateTime<Utc>) -> String {
    let mut parts = Vec::new();
    if entry.worktree.state.holds_a_worktree() {
        let idle = days_since(entry.last_active_at, now);
        parts.push(match idle {
            0 => "used today".to_owned(),
            1 => "idle 1 day".to_owned(),
            days => format!("idle {days} days"),
        });
        if let Some(at) = entry.prune_at {
            parts.push(match days_until(at, now) {
                0 => "removed at the next idle check".to_owned(),
                1 => "removed in 1 day".to_owned(),
                days => format!("removed in {days} days"),
            });
        }
    }
    if let Some(commits) = entry.commits {
        parts.push(format!("+{}", plural(commits, "commit", "commits")));
    }
    if let Some(uncommitted) = entry.uncommitted.filter(|count| *count > 0) {
        parts.push(format!("{uncommitted} uncommitted"));
    }
    if let (Some(behind), Some(host)) = (entry.behind.filter(|count| *count > 0), host_branch) {
        parts.push(format!("{behind} behind {host}"));
    }
    parts.join(" \u{b7} ")
}

/// The tags after an entry's state: `missing` when the directory is gone, and
/// the git operation the tree is in the middle of.
pub fn tags(entry: &WorktreeEntry) -> Vec<String> {
    let mut tags = Vec::new();
    if entry.worktree.state.holds_a_worktree() && !entry.on_disk {
        tags.push("missing".to_owned());
    }
    if let Some(what) = entry.in_progress {
        tags.push(format!("{} in progress", what.replace('_', "-")));
    }
    if let Some(merge) = &entry.worktree.merge {
        tags.push(format!("merging into {}", merge.target));
    }
    tags
}

/// What an orphan is, in a few words.
pub fn orphan_label(orphan: &Orphan) -> &'static str {
    match (orphan.missing, orphan.registered) {
        (true, _) => "git still lists it; the directory is gone",
        (false, true) => "git lists it; no session uses it",
        (false, false) => "a directory no session or git uses",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::chat_session::model::Worktree;
    use robi_core::ids::SessionId;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn entry(state: WorktreeState) -> WorktreeEntry {
        WorktreeEntry {
            session: SessionId::new(),
            title: Some("fix the login".into()),
            worktree: Worktree {
                path: "/w/.robi/worktrees/0193ab12".into(),
                branch: "robi/fix-login-0193ab12".into(),
                base: "0".repeat(40),
                base_ref: "HEAD".into(),
                state,
                setup_phase: None,
                message: None,
                phase_started_at: None,
                merge: None,
                branch_source: Default::default(),
            },
            last_used_at: at("2026-12-01T10:00:00Z"),
            last_active_at: at("2026-12-05T10:00:00Z"),
            on_disk: true,
            uncommitted: Some(4),
            commits: Some(3),
            behind: Some(12),
            in_progress: None,
            prune_at: Some(at("2026-12-19T10:00:00Z")),
        }
    }

    #[test]
    fn a_tree_reads_idle_time_removal_and_its_counts() {
        let now = at("2026-12-08T11:00:00Z");
        assert_eq!(
            facts(&entry(WorktreeState::Ready), Some("main"), now),
            "idle 3 days \u{b7} removed in 11 days \u{b7} +3 commits \u{b7} 4 uncommitted \u{b7} 12 behind main"
        );
    }

    #[test]
    fn a_removed_tree_has_no_idle_time_and_no_missing_tag() {
        let mut removed = entry(WorktreeState::Removed);
        removed.on_disk = false;
        removed.prune_at = None;
        removed.uncommitted = None;
        let now = at("2026-12-08T11:00:00Z");
        assert_eq!(
            facts(&removed, Some("main"), now),
            "+3 commits \u{b7} 12 behind main"
        );
        assert!(tags(&removed).is_empty());

        let mut gone = entry(WorktreeState::Ready);
        gone.on_disk = false;
        gone.in_progress = Some("cherry_pick");
        assert_eq!(tags(&gone), ["missing", "cherry-pick in progress"]);
    }

    #[test]
    fn the_idle_sentence_says_when_trees_are_kept() {
        assert_eq!(idle_sentence(14), "idle trees removed after 14 days");
        assert_eq!(idle_sentence(0), "idle trees kept");
    }
}
