//! Progress of a delete or a worktree removal, as the front ends show it.
//!
//! Nothing here is stored. The row says that a job is running
//! (`deleting_at`, or the `removing` worktree state); these frames say how far
//! it has got.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use chrono::Utc;
use robi_core::ids::SessionId;

use crate::domain::events::{EventBus, EventEnvelope};

/// What a background cleanup job is doing to a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupKind {
    /// The session goes, with everything it keeps.
    Delete,
    /// The worktree goes and the chat stays.
    Remove,
}

impl CleanupKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Delete => "delete",
            Self::Remove => "remove",
        }
    }
}

/// One step of a cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupStep {
    /// Stop the running turn.
    Stop,
    /// Save the uncommitted work under a snapshot ref.
    Snapshot,
    /// One `[worktrees.host] teardown` command.
    Teardown,
    /// `git worktree remove`.
    RemoveTree,
    /// Delete the branch, or keep it because it has commits.
    Branch,
    /// Release the container or microVM.
    Sandbox,
    /// Delete the session's row and stored data.
    Data,
}

impl CleanupStep {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Snapshot => "snapshot",
            Self::Teardown => "teardown",
            Self::RemoveTree => "remove_tree",
            Self::Branch => "branch",
            Self::Sandbox => "sandbox",
            Self::Data => "data",
        }
    }
}

/// One progress frame, as `robi.session.v1.cleanup` carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupFrame {
    pub job: CleanupKind,
    pub step: CleanupStep,
    /// The teardown command, as the user wrote it.
    pub command: Option<String>,
    /// One-based position of this step.
    pub index: usize,
    pub total: usize,
    pub started_at: chrono::DateTime<Utc>,
}

/// Publishes a job's steps in order.
pub struct CleanupProgress {
    sink: Option<(Arc<EventBus>, SessionId, CleanupKind)>,
    index: AtomicUsize,
    total: AtomicUsize,
}

impl CleanupProgress {
    pub fn new(events: Option<Arc<EventBus>>, session: SessionId, kind: CleanupKind) -> Self {
        Self {
            sink: events.map(|events| (events, session, kind)),
            index: AtomicUsize::new(0),
            total: AtomicUsize::new(0),
        }
    }

    /// Reports to nobody, for a cleanup no front end is watching.
    pub fn silent() -> Self {
        Self {
            sink: None,
            index: AtomicUsize::new(0),
            total: AtomicUsize::new(0),
        }
    }

    /// Set how many steps the job expects to report.
    pub fn expect(&self, total: usize) {
        self.total.store(total, Ordering::Relaxed);
    }

    /// Announce the step that is about to run.
    pub fn step(&self, step: CleanupStep, command: Option<&str>) {
        let index = self.index.fetch_add(1, Ordering::Relaxed) + 1;
        let Some((events, session, job)) = &self.sink else {
            return;
        };
        // A plan that came up short must not print "4 of 3".
        let total = self.total.load(Ordering::Relaxed).max(index);
        events.publish(EventEnvelope::session_cleanup(
            *session,
            &CleanupFrame {
                job: *job,
                step,
                command: command.map(str::to_owned),
                index,
                total,
                started_at: Utc::now(),
            },
        ));
    }
}
