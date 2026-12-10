use std::path::Path;

use async_trait::async_trait;
use robi_core::ids::SessionId;

use super::cleanup::CleanupProgress;
use super::model::Worktree;

/// What removing a session's worktree left behind, for the user to read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeCleanup {
    /// The branch that outlived the worktree because it has commits.
    pub kept_branch: Option<String>,
    /// Steps that failed without stopping the delete.
    pub warnings: Vec<String>,
}

/// Removes the data a chat session keeps outside its database row.
///
/// Today that is the session's blob directory under `sessions/<id>`. Plan
/// directories are **not** session data: since S9 they live in the workspace at
/// `.robi/plans/<name>/` and outlive the session that wrote them.
///
/// The domain performs no I/O, so this is the port and the adapter does the file
/// work — the same split as `WorkspaceRepository::canonicalize_root`.
///
/// Cleanup is best effort: a delete records a failure as a warning and still
/// removes the row, so a broken teardown cannot pin a session.
#[async_trait]
pub trait SessionDataCleaner: Send + Sync {
    async fn remove_session_data(&self, session: SessionId) -> Result<(), String>;

    /// Remove a session's worktree and everything the setup made outside it.
    ///
    /// Called before the row goes, so the caller still has the worktree record.
    /// The default does nothing: a cleaner that was never given a worktree
    /// harness has no worktree to remove.
    async fn remove_worktree(
        &self,
        session: SessionId,
        worktree: &Worktree,
        workspace_root: &Path,
        progress: &CleanupProgress,
    ) -> Result<WorktreeCleanup, String> {
        let _ = (session, worktree, workspace_root, progress);
        Ok(WorktreeCleanup::default())
    }

    /// How many progress steps [`Self::remove_worktree`] will report, so the
    /// total is known before the first one.
    async fn worktree_steps(&self, worktree: &Worktree, workspace_root: &Path) -> usize {
        let _ = (worktree, workspace_root);
        0
    }
}
