//! Deleting a session and removing a worktree, in the background.
//!
//! Both can take minutes: a teardown script, a tree with a large `target/`,
//! a sandbox that is slow to stop. So neither runs inside a request. A caller
//! gets an answer once the row says the work has started, and the work runs in
//! a task of its own that no closed connection can drop. It reports each step
//! on `robi.session.v1.cleanup`.
//!
//! One job runs per session. The row carries the mark (`deleting_at`, or the
//! `removing` worktree state), so a job the process did not finish is found and
//! run again at the next start, by [`Jobs::resume_interrupted`].

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use robi_core::ids::SessionId;
use tokio::sync::watch;

use crate::agent::worktree::Worktrees;
use crate::domain::chat_message::service::ChatMessageService;
use crate::domain::chat_session::cleanup::{CleanupKind, CleanupProgress, CleanupStep};
use crate::domain::chat_session::lease::{LeaseGuard, Resource, Scope};
use crate::domain::chat_session::model::{ChatSession, WorktreeState};
use crate::domain::error::ServiceError;

/// How often, and how many times, a cleanup another process holds is tried
/// again after startup.
const RETRY_EVERY: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(5)
};
const RETRIES: usize = 24;

/// The cleanup jobs of this process.
#[derive(Clone)]
pub struct Jobs {
    messages: Arc<ChatMessageService>,
    worktrees: Option<Arc<Worktrees>>,
    running: Arc<std::sync::Mutex<HashMap<SessionId, Running>>>,
    /// Held while a job is admitted, so two requests cannot both start one.
    admission: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Clone)]
struct Running {
    kind: CleanupKind,
    /// Closes when the job ends.
    done: watch::Receiver<()>,
}

/// A job's place in the table. Dropping it, on success, failure, or a panic,
/// frees the session.
struct Ticket {
    jobs: Jobs,
    session: SessionId,
    done: watch::Sender<()>,
}

impl Ticket {
    async fn finish(self) {
        let ours = {
            let mut running = self.jobs.table();
            // A delete that arrived during a removal has taken the place over.
            let ours = running
                .get(&self.session)
                .is_some_and(|job| job.done.same_channel(&self.done.subscribe()));
            if ours {
                running.remove(&self.session);
            }
            ours
        };
        if ours {
            self.jobs
                .messages
                .runtime
                .set_cleaning(self.session, false)
                .await;
        }
    }
}

impl Jobs {
    pub fn new(messages: Arc<ChatMessageService>, worktrees: Option<Arc<Worktrees>>) -> Self {
        Self {
            messages,
            worktrees,
            running: Arc::default(),
            admission: Arc::default(),
        }
    }

    /// Start deleting a session. Returns once the row says so; a delete already
    /// running is accepted again.
    ///
    /// Refused while another process holds the session.
    pub async fn delete(&self, session: SessionId) -> Result<(), ServiceError> {
        let _admission = self.admission.lock().await;
        let sessions = &self.messages.sessions;
        sessions.get_chat_session(session).await?;
        let before = self.table().get(&session).cloned();
        if before
            .as_ref()
            .is_some_and(|job| job.kind == CleanupKind::Delete)
        {
            return Ok(());
        }
        let lease = self.lease(session)?;
        sessions.mark_deleting(session).await?;
        let ticket = self.admit(session, CleanupKind::Delete).await;
        let jobs = self.clone();
        tokio::spawn(async move {
            // A removal in flight finishes first. The delete then finds a
            // parked tree and only has its branch left to deal with.
            if let Some(mut before) = before {
                while before.done.changed().await.is_ok() {}
            }
            jobs.run_delete(session, lease).await;
            ticket.finish().await;
        });
        Ok(())
    }

    /// Start removing a session's worktree, keeping the chat. Returns once the
    /// row says `removing`, with every refusal made first.
    pub async fn remove(&self, session: SessionId) -> Result<(), ServiceError> {
        let _admission = self.admission.lock().await;
        let worktrees = self.worktrees()?;
        match self.table().get(&session).map(|job| job.kind) {
            Some(CleanupKind::Remove) => return Ok(()),
            Some(CleanupKind::Delete) => {
                return Err(ServiceError::Conflict(
                    "this session is being deleted".into(),
                ));
            }
            None => {}
        }
        if self.messages.runtime.is_busy(session).await {
            return Err(ServiceError::Conflict(
                "the session is running a turn or setting up its worktree. Stop it or wait, then try again".into(),
            ));
        }
        let lease = self.lease(session)?;
        let before = worktrees.begin_park(session).await?;
        self.spawn_remove(worktrees, session, before, lease).await;
        Ok(())
    }

    /// Wait for the session's job, if it has one.
    pub async fn wait(&self, session: SessionId) {
        loop {
            let Some(mut job) = self.table().get(&session).cloned() else {
                return;
            };
            while job.done.changed().await.is_ok() {}
            // A ticket dropped by a panic leaves its entry behind.
            let mut running = self.table();
            if running
                .get(&session)
                .is_some_and(|entry| entry.done.same_channel(&job.done))
            {
                running.remove(&session);
            }
        }
    }

    /// Run again every delete and removal that an earlier process did not
    /// finish. Called once at startup.
    ///
    /// A session another process holds is left to it, and tried again for a
    /// couple of minutes: that process is often the one being restarted, still
    /// on its way out.
    pub async fn resume_interrupted(&self) {
        let sessions = match self.messages.sessions.list_chat_sessions(None).await {
            Ok(sessions) => sessions,
            Err(err) => {
                tracing::warn!(%err, "interrupted cleanups could not be listed");
                return;
            }
        };
        let mut held = Vec::new();
        for chat in sessions {
            if self.resume(&chat).await {
                held.push(chat.id);
            }
        }
        if !held.is_empty() {
            let jobs = self.clone();
            tokio::spawn(async move { jobs.retry_held(held).await });
        }
    }

    async fn retry_held(&self, mut held: Vec<SessionId>) {
        for _ in 0..RETRIES {
            tokio::time::sleep(RETRY_EVERY).await;
            let mut still = Vec::new();
            for session in held {
                // A row that is gone was finished by whoever held it.
                let Ok(chat) = self.messages.sessions.get_chat_session(session).await else {
                    continue;
                };
                if self.resume(&chat).await {
                    still.push(session);
                }
            }
            held = still;
            if held.is_empty() {
                return;
            }
        }
    }

    /// Run the session's unfinished cleanup, if it has one. True when another
    /// process holds the session, so it is worth trying again.
    async fn resume(&self, chat: &ChatSession) -> bool {
        let removing = chat
            .worktree
            .as_ref()
            .is_some_and(|worktree| worktree.state == WorktreeState::Removing);
        let resumed = if chat.deleting_at.is_some() {
            self.delete(chat.id).await
        } else if removing {
            self.resume_remove(chat.id).await
        } else {
            return false;
        };
        match resumed {
            Ok(()) => {
                tracing::info!(session = %chat.id, "resumed an interrupted cleanup");
                false
            }
            Err(err) => {
                tracing::info!(session = %chat.id, %err, "left an interrupted cleanup alone");
                matches!(err, ServiceError::Conflict(_))
            }
        }
    }

    async fn resume_remove(&self, session: SessionId) -> Result<(), ServiceError> {
        let _admission = self.admission.lock().await;
        let worktrees = self.worktrees()?;
        if self.table().contains_key(&session) {
            return Ok(());
        }
        let lease = self.lease(session)?;
        self.spawn_remove(worktrees, session, WorktreeState::Ready, lease)
            .await;
        Ok(())
    }

    async fn spawn_remove(
        &self,
        worktrees: Arc<Worktrees>,
        session: SessionId,
        before: WorktreeState,
        lease: LeaseGuard,
    ) {
        let ticket = self.admit(session, CleanupKind::Remove).await;
        let progress = self.progress(session, CleanupKind::Remove);
        tokio::spawn(async move {
            if let Err(err) = worktrees
                .finish_park(session, before, None, &progress)
                .await
            {
                tracing::warn!(%session, %err, "worktree removal failed");
                worktrees.sessions.publish_user_error(format!(
                    "The worktree was not removed: {}",
                    err.user_message()
                ));
            }
            drop(lease);
            ticket.finish().await;
        });
    }

    async fn run_delete(&self, session: SessionId, lease: LeaseGuard) {
        let sessions = &self.messages.sessions;
        let progress = self.progress(session, CleanupKind::Delete);
        // The stop, then the delete's own steps.
        progress.expect(sessions.delete_steps(session).await + 1);
        progress.step(CleanupStep::Stop, None);
        let result = async {
            self.messages.runtime.stop(session).await?;
            self.messages.runtime.wait_for_build(session).await;
            sessions.finish_delete(session, &progress).await
        }
        .await;
        match result {
            // Gone already is what was asked for.
            Ok(()) | Err(ServiceError::NotFound(_)) => {}
            Err(err) => {
                tracing::error!(%session, %err, "session delete failed");
                if let Err(err) = sessions.clear_deleting(session).await {
                    tracing::warn!(%session, %err, "the session still reads as being deleted");
                }
                sessions.publish_user_error(format!(
                    "The chat was not deleted: {}",
                    err.user_message()
                ));
            }
        }
        // Held until the row and the data are gone, so a second process cannot
        // start driving a session that is half deleted.
        drop(lease);
    }

    async fn admit(&self, session: SessionId, kind: CleanupKind) -> Ticket {
        let (done, receiver) = watch::channel(());
        self.table().insert(
            session,
            Running {
                kind,
                done: receiver,
            },
        );
        self.messages.runtime.set_cleaning(session, true).await;
        Ticket {
            jobs: self.clone(),
            session,
            done,
        }
    }

    fn table(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, Running>> {
        self.running
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn lease(&self, session: SessionId) -> Result<LeaseGuard, ServiceError> {
        self.messages
            .sessions
            .locks
            .try_acquire(&Resource::Session(session), Scope::Turn)
            .map_err(|error| error.conflict())
    }

    fn progress(&self, session: SessionId, kind: CleanupKind) -> CleanupProgress {
        CleanupProgress::new(self.messages.sessions.events.clone(), session, kind)
    }

    fn worktrees(&self) -> Result<Arc<Worktrees>, ServiceError> {
        self.worktrees
            .clone()
            .ok_or_else(|| ServiceError::NotFound("worktrees are not available".into()))
    }
}
