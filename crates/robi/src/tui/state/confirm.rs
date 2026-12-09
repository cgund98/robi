//! The one-line confirmation behind a destructive key.
//!
//! Its own mode rather than a flag on the overlay: the overlay's field owns
//! printable keys, so `y` would be a character in a filter and a confirmation at
//! once. A mode above the overlay keeps `(Mode, Focus, Key) -> Command` a table.

use robi_core::ids::{SessionId, WorkspaceId};

/// What the confirmation will do if it is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    DeleteSession(SessionId),
    DeleteWorkspace(WorkspaceId),
    Compact(SessionId),
    /// Turn this workspace's project MCP servers on, or off.
    McpTrust {
        workspace: WorkspaceId,
        enable: bool,
    },
    /// Take a session's tree off disk; the chat and the branch stay.
    RemoveWorktree(SessionId),
    /// Remove a leftover directory under `.robi/worktrees`.
    RemoveOrphan {
        workspace: WorkspaceId,
        name: String,
    },
}

/// A session's worktree, as the delete confirmation names it. `counts` is
/// `(commits, uncommitted)` once the detail is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTree {
    pub branch: String,
    pub counts: Option<(usize, usize)>,
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The question, and the thing it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm {
    pub target: Target,
    /// The question, naming what is about to go.
    pub question: String,
    /// A second sentence: what else the action takes with it.
    pub detail: Option<String>,
}

impl Confirm {
    /// `Delete “a session”?` and what goes with it: uncommitted files in its
    /// worktree, the worktree and branch, and a running turn.
    pub fn delete_session(
        id: SessionId,
        title: &str,
        running: bool,
        tree: Option<&SessionTree>,
    ) -> Self {
        let mut parts = Vec::new();
        if let Some(tree) = tree {
            if let Some((_, uncommitted)) = tree.counts.filter(|(_, uncommitted)| *uncommitted > 0)
            {
                parts.push(format!(
                    "{} in its worktree will be lost",
                    plural(uncommitted, "uncommitted file", "uncommitted files")
                ));
            }
            match tree.counts {
                Some((commits, _)) if commits > 0 => parts.push(format!(
                    "branch {} has {} and is kept",
                    tree.branch,
                    plural(commits, "commit", "commits")
                )),
                _ => parts.push(format!(
                    "its worktree and branch {} are removed",
                    tree.branch
                )),
            }
        }
        if running {
            parts.push("a running turn will be stopped".to_owned());
        }
        Self {
            target: Target::DeleteSession(id),
            question: format!("Delete \u{201c}{title}\u{201d}?"),
            detail: (!parts.is_empty()).then(|| parts.join("; ")),
        }
    }

    /// `Compact “a chat”?` and what it does to the transcript.
    ///
    /// A confirmation, not a mode of its own: it asks one yes/no question, which is
    /// exactly what the delete confirmation asks, and a second chrome for one
    /// question would be two ways to answer it.
    pub fn compact(id: SessionId, title: &str) -> Self {
        Self {
            target: Target::Compact(id),
            question: format!("Compact \u{201c}{title}\u{201d}?"),
            detail: Some("older messages become one summary".to_owned()),
        }
    }

    /// `Trust the project servers in “.robi/mcp.json”?` and what approving runs.
    ///
    /// Enabling starts processes a repository asked for, which is the one thing
    /// the hash exists to make deliberate. Disabling only stops them.
    pub fn mcp_trust(workspace: WorkspaceId, path: &str, enable: bool) -> Self {
        let target = Target::McpTrust { workspace, enable };
        if enable {
            Self {
                target,
                question: "Trust this workspace's project MCP servers?".to_owned(),
                detail: Some(format!("{path} will start for this workspace")),
            }
        } else {
            Self {
                target,
                question: "Turn this workspace's project MCP servers off?".to_owned(),
                detail: Some(format!("{path} stays on disk, unread")),
            }
        }
    }

    /// `Remove the worktree of “a chat”?` and what is kept.
    ///
    /// Nothing is lost: the branch keeps the commits, and uncommitted work is
    /// saved beside it and put back when the next message recreates the tree.
    pub fn remove_worktree(
        id: SessionId,
        title: &str,
        branch: &str,
        uncommitted: Option<usize>,
    ) -> Self {
        let mut detail = format!("The chat and branch {branch} are kept.");
        match uncommitted {
            Some(count) if count > 0 => detail.push_str(&format!(
                " {} saved and restored when you send again.",
                plural(count, "uncommitted file is", "uncommitted files are")
            )),
            _ => detail.push_str(" Sending again recreates the tree."),
        }
        Self {
            target: Target::RemoveWorktree(id),
            question: format!("Remove the worktree of \u{201c}{title}\u{201d}?"),
            detail: Some(detail),
        }
    }

    /// `Remove the leftover worktree “0193ab12”?` and where it is.
    pub fn remove_orphan(workspace: WorkspaceId, name: &str, path: &str) -> Self {
        Self {
            target: Target::RemoveOrphan {
                workspace,
                name: name.to_owned(),
            },
            question: format!("Remove the leftover worktree \u{201c}{name}\u{201d}?"),
            detail: Some(format!("{path} is deleted; no session uses it.")),
        }
    }

    /// `Remove “robi”?` and the sessions that go with it.
    pub fn delete_workspace(id: WorkspaceId, name: &str) -> Self {
        Self {
            target: Target::DeleteWorkspace(id),
            question: format!("Remove \u{201c}{name}\u{201d}?"),
            detail: Some("its sessions will be deleted".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_session_says_its_turn_will_be_stopped() {
        let confirm = Confirm::delete_session(SessionId::new(), "a chat", true, None);
        assert_eq!(confirm.question, "Delete \u{201c}a chat\u{201d}?");
        assert_eq!(
            confirm.detail.as_deref(),
            Some("a running turn will be stopped")
        );
        assert!(matches!(confirm.target, Target::DeleteSession(_)));

        let idle = Confirm::delete_session(SessionId::new(), "a chat", false, None);
        assert_eq!(idle.detail, None);
    }

    #[test]
    fn a_session_with_a_worktree_says_what_the_delete_removes() {
        let mut tree = SessionTree {
            branch: "robi/fix-login".to_owned(),
            counts: None,
        };
        let unread = Confirm::delete_session(SessionId::new(), "a chat", false, Some(&tree));
        assert_eq!(
            unread.detail.as_deref(),
            Some("its worktree and branch robi/fix-login are removed")
        );

        tree.counts = Some((2, 3));
        let dirty = Confirm::delete_session(SessionId::new(), "a chat", true, Some(&tree));
        assert_eq!(
            dirty.detail.as_deref(),
            Some(
                "3 uncommitted files in its worktree will be lost; \
                 branch robi/fix-login has 2 commits and is kept; \
                 a running turn will be stopped"
            )
        );
    }

    #[test]
    fn removing_a_worktree_says_the_chat_and_branch_are_kept() {
        let id = SessionId::new();
        let confirm = Confirm::remove_worktree(id, "fix", "robi/fix-0193ab12", Some(4));
        assert_eq!(confirm.target, Target::RemoveWorktree(id));
        assert_eq!(
            confirm.detail.as_deref(),
            Some(
                "The chat and branch robi/fix-0193ab12 are kept. \
                 4 uncommitted files are saved and restored when you send again."
            )
        );
        let clean = Confirm::remove_worktree(id, "fix", "robi/fix-0193ab12", Some(0));
        assert!(clean
            .detail
            .unwrap()
            .ends_with("Sending again recreates the tree."));
    }

    #[test]
    fn removing_a_workspace_names_the_sessions_it_takes() {
        let id = WorkspaceId::new();
        let confirm = Confirm::delete_workspace(id, "robi");
        assert_eq!(confirm.target, Target::DeleteWorkspace(id));
        assert_eq!(confirm.question, "Remove \u{201c}robi\u{201d}?");
        assert_eq!(
            confirm.detail.as_deref(),
            Some("its sessions will be deleted")
        );
    }
}

#[test]
fn trusting_names_the_file_that_will_start() {
    let confirm = Confirm::mcp_trust(WorkspaceId::new(), "/w/.robi/mcp.json", true);
    assert!(confirm.question.contains("Trust"), "{}", confirm.question);
    assert_eq!(
        confirm.detail.as_deref(),
        Some("/w/.robi/mcp.json will start for this workspace")
    );
    assert!(matches!(
        confirm.target,
        Target::McpTrust { enable: true, .. }
    ));
}

#[test]
fn turning_it_off_says_the_file_stays_on_disk() {
    let confirm = Confirm::mcp_trust(WorkspaceId::new(), "/w/.robi/mcp.json", false);
    assert_eq!(
        confirm.detail.as_deref(),
        Some("/w/.robi/mcp.json stays on disk, unread")
    );
    assert!(matches!(
        confirm.target,
        Target::McpTrust { enable: false, .. }
    ));
}
