use async_trait::async_trait;
use robi_core::ids::{SessionId, ToolCallId};

use crate::domain::error::ServiceError;

/// What [`ChatRuntime::submit`] decided.
///
/// `Accepted` means the session actor has the instruction. The model has not
/// run yet. `AwaitingApproval` means the transcript is paused on a tool
/// decision, so the instruction was not queued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitOutcome {
    Accepted,
    AwaitingApproval,
    /// The instruction waits for the session's worktree: being made, waiting
    /// for approval, or failed. No turn has started; the row's worktree state
    /// says what the session waits for.
    Held,
}

/// The port that serializes instructions for one chat session.
///
/// HTTP checks that the session exists and that the instruction has text, then
/// calls this. The implementation owns the per-session actor.
#[async_trait]
pub trait ChatRuntime: Send + Sync {
    async fn submit(
        &self,
        session: SessionId,
        instruction: String,
        images: Vec<robi_core::message::ImageAttachment>,
        files: Vec<robi_core::message::FileAttachment>,
    ) -> Result<SubmitOutcome, ServiceError>;

    /// Sessions whose actor is running. Not persisted; idle sessions are absent.
    async fn running_session_ids(&self) -> Vec<SessionId>;

    /// Approve or reject one call, then resume the paused turn.
    ///
    /// `reject` is the reason the model reads. `None` approves the call.
    async fn decide(
        &self,
        session: SessionId,
        call: ToolCallId,
        reject: Option<String>,
    ) -> Result<(), ServiceError>;

    /// Cancel the in-flight turn and drop any instruction that has not started.
    ///
    /// Returns after that session's actor has exited. An idle session is a no-op.
    async fn stop(&self, session: SessionId) -> Result<(), ServiceError>;

    /// Summarize an older prefix and rewrite the transcript.
    ///
    /// `Ok` means the actor accepted the job; completion is the
    /// `transcript_compacted` event. `Err(Conflict)` when the actor is running,
    /// the transcript is awaiting approval, or there is nothing to compact.
    async fn compact(&self, session: SessionId) -> Result<(), ServiceError>;

    /// Start the instruction a worktree setup gate is holding.
    ///
    /// A runtime that never holds an instruction has nothing to resume, so the
    /// default does nothing. The front end calls this after the user approves,
    /// skips, retries, or continues without a setup.
    async fn resume_pending(&self, _session: SessionId) -> Result<(), ServiceError> {
        Ok(())
    }

    /// Apply a decision from the worktree card: `approve`, `skip`, `retry`, or
    /// `continue_without_setup`.
    ///
    /// Returns once the decision is stored. A setup it starts runs in the
    /// background, and the held instruction starts when the tree is ready.
    async fn decide_worktree(&self, session: SessionId, action: &str) -> Result<(), ServiceError> {
        let _ = action;
        Err(ServiceError::NotFound(format!("{session} has no worktree")))
    }
    /// Whether this process is running a turn on the session or building its
    /// worktree. Removing or merging a tree waits for neither, so the routes
    /// refuse while this is true.
    async fn is_busy(&self, _session: SessionId) -> bool {
        false
    }

    /// Mark a session as having a cleanup job, or clear the mark. A marked
    /// session reads as busy.
    async fn set_cleaning(&self, _session: SessionId, _cleaning: bool) {}

    /// Wait until no worktree build is running for the session, so a delete
    /// does not remove a tree that is still being made.
    async fn wait_for_build(&self, _session: SessionId) {}

    /// The sessions [`Self::is_busy`] would name, for the idle worktree job.
    async fn busy_session_ids(&self) -> Vec<SessionId> {
        self.running_session_ids().await
    }
}
