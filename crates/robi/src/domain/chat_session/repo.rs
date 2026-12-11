use async_trait::async_trait;
use chrono::{DateTime, Utc};
use robi_core::ids::{SessionId, WorkspaceId};

use crate::domain::{
    chat_session::model::{
        BranchSource, ChatSession, CreateChatSessionCommand, MergeRequest, SetupPhase, TurnDisplay,
        UpdateChatSessionCommand, Worktree, WorktreeState,
    },
    error::ServiceError,
    settings::Mechanism,
};

/// Persistence for chat session metadata.
///
/// `None` from [`ChatSessionRepository::get_chat_session`] means the row is absent. The
/// service turns that into [`ServiceError::NotFound`]. Update and delete report
/// a missing row themselves, because they already know whether a write landed.
#[async_trait]
pub trait ChatSessionRepository: Send + Sync {
    async fn create_chat_session(
        &self,
        command: CreateChatSessionCommand,
    ) -> Result<ChatSession, ServiceError>;

    async fn get_chat_session(&self, id: SessionId) -> Result<Option<ChatSession>, ServiceError>;

    /// Every chat session, or those in `workspace_id` when it is set.
    ///
    /// Order is `last_used_at` descending, then `id` descending.
    async fn list_chat_sessions(
        &self,
        workspace_id: Option<WorkspaceId>,
    ) -> Result<Vec<ChatSession>, ServiceError>;

    async fn update_chat_session(
        &self,
        command: UpdateChatSessionCommand,
    ) -> Result<ChatSession, ServiceError>;

    /// Write `title` only when the stored title is null.
    ///
    /// `Ok(None)` means the row exists and already has a title, so nothing was
    /// written. `updated_at` moves when the write lands. `last_used_at` does not.
    async fn set_title_if_unset(
        &self,
        id: SessionId,
        title: String,
    ) -> Result<Option<ChatSession>, ServiceError>;

    /// Store the display summary. `updated_at` and `last_used_at` stay put.
    ///
    /// A missing session is [`ServiceError::NotFound`].
    ///
    /// The write also settles the row: `turn_settled` is stored from
    /// [`TurnDisplay::is_settled`], so a display the transcript agrees with is what
    /// takes the session off the next start's repair list.
    async fn set_turn_display(
        &self,
        id: SessionId,
        display: TurnDisplay,
    ) -> Result<(), ServiceError>;

    /// Sessions whose `turn_display` is not known to match the transcript.
    ///
    /// Only these are worth reading at startup. A session enters the list when a
    /// turn starts, and leaves it when [`Self::set_turn_display`] stores a
    /// settled display. Order is `last_used_at` descending, then `id` descending.
    async fn list_unsettled_chat_sessions(&self) -> Result<Vec<ChatSession>, ServiceError>;

    async fn delete_chat_session(&self, id: SessionId) -> Result<(), ServiceError>;

    /// Mark the session as being deleted, or clear the mark. `updated_at` and
    /// `last_used_at` stay put.
    ///
    /// The default does nothing: a fake whose delete finishes in one call has
    /// no use for the mark.
    async fn set_deleting(
        &self,
        id: SessionId,
        deleting_at: Option<DateTime<Utc>>,
    ) -> Result<(), ServiceError> {
        let _ = (id, deleting_at);
        Ok(())
    }

    /// Store the worktree a session's first turn made.
    ///
    /// The default refuses, which is what every in-memory fake wants: worktrees
    /// are a repository feature, and a fake that never sees one never calls
    /// this.
    async fn set_worktree(&self, id: SessionId, worktree: Worktree) -> Result<(), ServiceError> {
        let _ = (id, worktree);
        Err(unsupported_worktree())
    }

    /// Move the worktree to another state, set or clear its setup phase, and
    /// replace its message. The phase start time resets whenever the state or
    /// the phase changes.
    async fn set_worktree_state(
        &self,
        id: SessionId,
        state: WorktreeState,
        phase: Option<SetupPhase>,
        message: Option<String>,
    ) -> Result<(), ServiceError> {
        let _ = (id, state, phase, message);
        Err(unsupported_worktree())
    }

    /// Store or clear the merge the user started.
    async fn set_worktree_merge(
        &self,
        id: SessionId,
        merge: Option<MergeRequest>,
    ) -> Result<(), ServiceError> {
        let _ = (id, merge);
        Err(unsupported_worktree())
    }

    /// Rename the stored branch and record where the name came from. The
    /// worktree's `git branch -m` already ran.
    async fn set_worktree_branch(
        &self,
        id: SessionId,
        branch: String,
        source: BranchSource,
    ) -> Result<(), ServiceError> {
        let _ = (id, branch, source);
        Err(unsupported_worktree())
    }

    /// Store the sandbox a Default session just ran under, and return the value
    /// the row holds afterwards.
    ///
    /// A compare-and-set: the write lands only while the column is still null,
    /// so two subagents making their first call at once cannot split a session
    /// across two mechanisms. Both callers get the same answer, and the second
    /// write is a no-op.
    async fn store_sandbox_mechanism(
        &self,
        id: SessionId,
        mechanism: Mechanism,
    ) -> Result<Mechanism, ServiceError> {
        let _ = (id, mechanism);
        Err(ServiceError::BadRequest(
            "this repository stores no sandbox mechanism".into(),
        ))
    }
}

fn unsupported_worktree() -> ServiceError {
    ServiceError::BadRequest("this repository stores no worktrees".into())
}
