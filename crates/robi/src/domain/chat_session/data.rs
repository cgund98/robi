use std::path::Path;

use async_trait::async_trait;
use robi_core::ids::SessionId;

use super::model::Worktree;

/// Removes the data a chat session keeps outside its database row.
///
/// Today that is the session's blob directory under `sessions/<id>`. Plan
/// directories are **not** session data: since S9 they live in the workspace at
/// `.robi/plans/<name>/` and outlive the session that wrote them.
///
/// The domain performs no I/O, so this is the port and the adapter does the file
/// work — the same split as `WorkspaceRepository::canonicalize_root`.
///
/// Cleanup is best effort: `delete_chat_session` logs a failure and still
/// reports success, because the chat session row is already gone.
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
    ) -> Result<(), String> {
        let _ = (session, worktree, workspace_root);
        Ok(())
    }
}
