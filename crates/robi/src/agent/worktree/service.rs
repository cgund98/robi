//! The harness: making, preparing, and removing a session's worktree.
//!
//! A send calls [`Worktrees::begin`], which is fast: it reads the table, checks
//! the cap, and records the tree it is about to make. Everything slow runs in
//! [`Worktrees::build`], which the runtime spawns in the background: `git
//! worktree add`, the `include` copy, and both setups. Every outcome of the
//! build is written to the session row, with a sentence the front ends show, so
//! nothing is left in the log alone.
//!
//! [`Worktrees::remove`] runs from the session delete, before the row goes, so
//! the worktree record is still there to read.
//!
//! A session only gets a tree when its new-chat toggle asked for one, so
//! nothing here runs for a session left off, and nothing runs for a second
//! turn: a session can only ever have one worktree, and its root does not move
//! after the branch is made. The `[worktrees]` table is optional; without it the
//! tree is built from [`config::defaults`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use robi_core::ids::{SessionId, WorkspaceId};

use crate::agent::sandbox::project_files;
use crate::agent::sandbox::{NetworkMode, Profile, WriteAccess};
use crate::agent::worktree::setup::{Hooks, Log};
use crate::agent::worktree::{config, git, include, paths, setup};
use crate::domain::chat_session::cleanup::{CleanupProgress, CleanupStep};
use crate::domain::chat_session::model::{
    BranchSource, ChatSession, SetupPhase, Worktree, WorktreeState, WORKTREE_ROOT,
};
use crate::domain::chat_session::service::ChatSessionService;
use crate::domain::error::ServiceError;
use crate::domain::events::WorktreeProgress;
use crate::domain::settings::{keys, store::SettingsStore};
use crate::domain::workspace::model::Workspace;

/// What a send, or a decision on the card, learned about the worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// The session's root is settled. Run the turn.
    Ready,
    /// The setup is not approved, or failed. The instruction waits in the slot
    /// for the user's decision.
    Waiting,
    /// The row says `preparing`. Run [`Worktrees::build`] unless a build is
    /// already running, and hold the instruction until it ends.
    Build,
}

/// What a finished build left the session in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preparation {
    /// The tree is ready. Start the held instruction.
    Ready,
    /// The setup needs approval, or failed. The row says which and why.
    Waiting,
}

/// What the card offers and what the window bar shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub worktree: Worktree,
    pub include: Vec<String>,
    pub pass_env: Vec<String>,
    /// Whether the table has a host section, whether the machine switch allows it.
    pub host_setup: bool,
    pub sandbox_setup: bool,
    pub host_setup_enabled: bool,
    /// The commands the card asks the user to approve.
    pub host_commands: Vec<String>,
    pub host_teardown: Vec<String>,
    pub sandbox_commands: Vec<String>,
    /// `unrestricted` or `deny`, when there is a sandbox section.
    pub sandbox_network: Option<String>,
    /// Whether the current digest is approved.
    pub approved: bool,
    /// Why the workspace's `mechanism` is still waiting, when it is. The card
    /// shows it beside the setup commands: approving setup approves this too.
    pub mechanism_reason: Option<String>,
    /// Where the setup log is, once the tree has a path.
    pub log_path: Option<String>,
    pub uncommitted: usize,
    pub commits: usize,
    /// Whether **Undo squash** would put an older branch tip back.
    pub undo_available: bool,
}

/// The four decisions the card offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeAction {
    Approve,
    Skip,
    Retry,
    ContinueWithoutSetup,
}

impl WorktreeAction {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "approve" => Ok(Self::Approve),
            "skip" => Ok(Self::Skip),
            "retry" => Ok(Self::Retry),
            "continue_without_setup" => Ok(Self::ContinueWithoutSetup),
            _ => Err(format!("unknown worktree action: {value}")),
        }
    }
}

/// What removing a worktree did, for the delete result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removal {
    pub uncommitted: usize,
    pub commits: usize,
    /// The branch outlived the worktree: it has commits, or it existed before
    /// the session.
    pub kept_branch: bool,
    /// Steps that failed without stopping the removal.
    pub warnings: Vec<String>,
}

/// A teardown that is approved and due to run.
struct Teardown {
    commands: Vec<String>,
    env: Vec<(String, String)>,
    timeout: std::time::Duration,
}

/// Why a build stopped. A `Failed` is the user's to read and is stored on the
/// row; a `Store` means the row itself could not be written.
enum BuildError {
    Failed(SetupPhase, String),
    Store(ServiceError),
}

impl From<ServiceError> for BuildError {
    fn from(err: ServiceError) -> Self {
        Self::Store(err)
    }
}

/// The message a row still in `preparing` gets when robi starts again.
pub const INTERRUPTED: &str =
    "robi stopped during worktree setup. Retry to make the worktree and run your message";

/// The worktree harness, shared by the runtime, the routes, and the delete.
pub struct Worktrees {
    pub sessions: Arc<ChatSessionService>,
    pub settings: Option<Arc<dyn SettingsStore>>,
    /// The user's home, for the setup environment and the toolchain reads.
    pub home: PathBuf,
    /// Recreation notes waiting for the turn they belong to.
    pub notes: std::sync::Mutex<std::collections::HashMap<SessionId, String>>,
    /// The output of the last commit a hook refused, per session, for **Ask
    /// the agent to fix**. Cleared by the next commit that lands.
    pub hook_failures: std::sync::Mutex<std::collections::HashMap<SessionId, String>>,
    /// The session's pull request, for the prompt block. `None` in tests that
    /// have no forge.
    pub change_requests: Option<Arc<dyn crate::domain::change_request::ChangeRequestRepository>>,
}

impl Worktrees {
    /// Decide what a send does about the worktree, quickly.
    ///
    /// A table that does not parse and a full workspace are refused here, so the
    /// composer shows the error and keeps the draft. A new tree is recorded as
    /// `preparing` and left to [`Self::build`].
    pub async fn begin(&self, session: SessionId) -> Result<Gate, ServiceError> {
        let chat = self.sessions.get_chat_session(session).await?;
        chat.ensure_not_deleting()?;
        match chat.worktree.as_ref().map(|worktree| worktree.state) {
            Some(WorktreeState::Removing) => Err(removing()),
            Some(WorktreeState::Root) => Ok(Gate::Ready),
            // One `stat` per send: a tree deleted from disk is made again
            // rather than leaving every shell call in a missing directory.
            Some(WorktreeState::Ready) => {
                let worktree = chat.worktree.as_ref().expect("matched a worktree");
                if worktree.path.is_empty() || Path::new(&worktree.path).is_dir() {
                    return Ok(Gate::Ready);
                }
                tracing::info!(%session, path = %worktree.path, "worktree directory missing; recreating it");
                self.sessions
                    .set_worktree_state(
                        session,
                        WorktreeState::Preparing,
                        Some(SetupPhase::Create),
                        Some(RECREATING.to_owned()),
                    )
                    .await?;
                Ok(Gate::Build)
            }
            Some(WorktreeState::Removed) | Some(WorktreeState::Merged) => self.unpark(chat).await,
            Some(WorktreeState::AwaitingSetup) | Some(WorktreeState::SetupFailed) => {
                Ok(Gate::Waiting)
            }
            Some(WorktreeState::Preparing) => Ok(Gate::Build),
            None => self.start(chat).await,
        }
    }

    /// Make the tree if it is missing, then run whatever setup is approved.
    ///
    /// Every outcome is stored on the row. The error is only for a row that
    /// could not be written.
    pub async fn build(&self, session: SessionId) -> Result<Preparation, ServiceError> {
        match self.build_inner(session).await {
            Ok(preparation) => Ok(preparation),
            Err(BuildError::Failed(phase, message)) => {
                tracing::warn!(%session, phase = phase.as_str(), %message, "worktree setup failed");
                if let Ok(chat) = self.sessions.get_chat_session(session).await {
                    if let Some(worktree) = chat.worktree.as_ref().filter(|w| !w.path.is_empty()) {
                        let path = Path::new(&worktree.path);
                        // The log beside a tree another session holds is that
                        // session's log, not this one's.
                        let shared = self
                            .path_holder(chat.workspace_id, session, path)
                            .await
                            .ok()
                            .flatten()
                            .is_some();
                        if !shared {
                            let log = Log::for_worktree(path);
                            log.line(&format!("!! {} failed: {message}", phase.as_str()))
                                .await;
                        }
                    }
                }
                self.sessions
                    .set_worktree_state(
                        session,
                        WorktreeState::SetupFailed,
                        Some(phase),
                        Some(message),
                    )
                    .await?;
                Ok(Preparation::Waiting)
            }
            Err(BuildError::Store(err)) => {
                let _ = self
                    .sessions
                    .set_worktree_state(
                        session,
                        WorktreeState::SetupFailed,
                        Some(SetupPhase::Create),
                        Some(format!("the session could not be updated: {err}")),
                    )
                    .await;
                Err(err)
            }
        }
    }

    /// Apply a decision from the card and say what the runtime does next.
    pub async fn decide(
        &self,
        session: SessionId,
        action: WorktreeAction,
    ) -> Result<Gate, ServiceError> {
        let chat = self.sessions.get_chat_session(session).await?;
        chat.ensure_not_deleting()?;
        if chat
            .worktree
            .as_ref()
            .is_some_and(|worktree| worktree.state == WorktreeState::Removing)
        {
            return Err(removing());
        }
        match action {
            WorktreeAction::Approve => self.approve(session).await,
            WorktreeAction::Skip | WorktreeAction::ContinueWithoutSetup => self.skip(session).await,
            WorktreeAction::Retry => self.retry(session).await,
        }
    }

    /// Approve the setup digest, then build as a retry does.
    ///
    /// The setup card is the session's first question, so a workspace
    /// `mechanism` waiting for approval is approved here as well, and the value
    /// is stored before setup runs. Otherwise setup would run under the global
    /// mechanism and the first turn under the declared one.
    pub async fn approve(&self, session: SessionId) -> Result<Gate, ServiceError> {
        let (chat, _, table) = self.context(session).await?;
        if let Some(table) = table {
            let digest = self.digest(&table).await?;
            self.store_grant(&digest).await?;
        }
        if chat.sandbox.mechanism.is_none() {
            let workspace = self.workspace_mechanism(&chat).await;
            if let Some(reason) = workspace.pending_reason() {
                if let Some(settings) = self.settings.as_ref() {
                    crate::agent::sandbox::project_mechanism::grant(
                        settings.as_ref(),
                        &workspace.digest,
                    )
                    .await
                    .map_err(ServiceError::BadRequest)?;
                }
                tracing::info!(%session, reason = %reason, "worktree setup approved the workspace mechanism");
            }
            self.sessions
                .store_sandbox_mechanism(session, workspace.intended())
                .await?;
        }
        self.retry(session).await
    }

    /// Make the worktree usable without running anything, for this session only.
    ///
    /// The grant is not stored, so the next session asks again. A tree that was
    /// never made cannot be continued in.
    pub async fn skip(&self, session: SessionId) -> Result<Gate, ServiceError> {
        let chat = self.sessions.get_chat_session(session).await?;
        let made = chat.worktree.as_ref().is_some_and(|worktree| {
            !worktree.path.is_empty() && Path::new(&worktree.path).is_dir()
        });
        if !made {
            return Err(ServiceError::Conflict(
                "the worktree was not made, so there is nothing to continue in. Fix .robi/sandbox.toml and retry".into(),
            ));
        }
        self.sessions
            .set_worktree_state(session, WorktreeState::Ready, None, None)
            .await?;
        Ok(Gate::Ready)
    }

    /// Build again after a failure, a skip, or an approval.
    ///
    /// An unapproved setup returns the session to the card instead.
    pub async fn retry(&self, session: SessionId) -> Result<Gate, ServiceError> {
        let (_, _, table) = self.context(session).await?;
        let Some(table) = table else {
            self.sessions
                .set_worktree_state(session, WorktreeState::Ready, None, None)
                .await?;
            return Ok(Gate::Ready);
        };
        if table.needs_approval() {
            let digest = self.digest(&table).await?;
            if !self.approved(&digest).await {
                self.sessions
                    .set_worktree_state(session, WorktreeState::AwaitingSetup, None, None)
                    .await?;
                return Ok(Gate::Waiting);
            }
        }
        self.sessions
            .set_worktree_state(
                session,
                WorktreeState::Preparing,
                Some(SetupPhase::Create),
                None,
            )
            .await?;
        Ok(Gate::Build)
    }

    /// Move every row left in `preparing` to `setup_failed`.
    ///
    /// Called once at startup. A build does not survive the process, and the
    /// instruction it held lived only in memory, so the user is told both. A
    /// session whose `Turn` lease another process holds is mid-build there and
    /// is left alone.
    pub async fn sweep_interrupted(&self) {
        let sessions = match self.sessions.repository.list_chat_sessions(None).await {
            Ok(sessions) => sessions,
            Err(err) => {
                tracing::warn!(%err, "worktree sweep could not list sessions");
                return;
            }
        };
        for chat in sessions {
            let Some(worktree) = &chat.worktree else {
                continue;
            };
            if worktree.state != WorktreeState::Preparing {
                continue;
            }
            let Ok(_guard) = self.sessions.locks.try_acquire(
                &crate::domain::chat_session::lease::Resource::Session(chat.id),
                crate::domain::chat_session::lease::Scope::Turn,
            ) else {
                continue;
            };
            let phase = worktree.setup_phase.unwrap_or(SetupPhase::Create);
            if let Err(err) = self
                .sessions
                .set_worktree_state(
                    chat.id,
                    WorktreeState::SetupFailed,
                    Some(phase),
                    Some(INTERRUPTED.to_owned()),
                )
                .await
            {
                tracing::warn!(session = %chat.id, %err, "interrupted worktree setup not recorded");
            }
        }
    }

    /// Remove the worktree and the branch, if the branch has nothing to keep.
    ///
    /// The teardown runs first, from the record beside the tree, and only when
    /// it is still approved. A broken teardown is reported and never pins the
    /// directory on disk. Safe to run again after an interruption.
    pub async fn remove(
        &self,
        session: SessionId,
        worktree: &Worktree,
        workspace_root: &Path,
        progress: &CleanupProgress,
    ) -> Result<Removal, String> {
        let path = PathBuf::from(&worktree.path);
        let mut removal = Removal {
            // Counted from the repository, not the tree: a half-removed tree
            // cannot answer, and reading that as "no commits" would delete
            // the branch.
            commits: commits_to_keep(workspace_root, worktree).await,
            ..Removal::default()
        };
        if !worktree.path.is_empty() && path.exists() {
            if git::is_worktree(&path).await {
                removal.uncommitted = git::counts(&path, &worktree.base)
                    .await
                    .map(|counts| counts.uncommitted)
                    .unwrap_or_default();
            }
            if let Some(warning) = self.teardown(&path, workspace_root, progress).await {
                removal.warnings.push(warning);
            }
            progress.step(CleanupStep::RemoveTree, None);
            git::force_remove_tree(workspace_root, &path)
                .await
                .map_err(|err| format!("git worktree remove: {err}"))?;
        }
        remove_sidecars(&path).await;
        git::delete_ref(workspace_root, &paths::snapshot_ref(session)).await;
        git::forget_undo(workspace_root, session).await;
        progress.step(CleanupStep::Branch, None);
        if self
            .merged_on_forge(session, workspace_root, worktree)
            .await
        {
            // The pull request merged and the remote has every commit: the
            // branch's work is on the forge, so the local branch goes.
            if let Err(err) = git::delete_branch(workspace_root, &worktree.branch).await {
                tracing::warn!(%session, %err, "merged branch was not deleted");
                removal.kept_branch = true;
            }
        } else if removal.commits > 0 || worktree.branch_source == BranchSource::Existing {
            removal.kept_branch = true;
        } else if !worktree.branch.is_empty() {
            match git::delete_branch(workspace_root, &worktree.branch).await {
                Ok(_) => {}
                Err(err) => tracing::warn!(%session, %err, "worktree branch was not deleted"),
            }
        }
        if let Err(err) = git::prune(workspace_root).await {
            tracing::warn!(%session, %err, "git worktree prune failed");
        }
        let _ = self
            .sessions
            .set_worktree_state(session, WorktreeState::Removed, None, None)
            .await;
        Ok(removal)
    }

    /// The session's pull request merged from this branch, and the remote
    /// branch holds every local commit.
    async fn merged_on_forge(
        &self,
        session: SessionId,
        workspace_root: &Path,
        worktree: &Worktree,
    ) -> bool {
        let Some(repo) = &self.change_requests else {
            return false;
        };
        let Ok(Some(record)) = repo.latest_for(session).await else {
            return false;
        };
        if record.state != crate::domain::change_request::ChangeRequestState::Merged
            || record.source_branch != worktree.branch
            || record.remote.is_empty()
        {
            return false;
        }
        let remote = format!("refs/remotes/{}/{}", record.remote, worktree.branch);
        git::rev_parse(workspace_root, &remote).await.is_some()
            && git::run(
                workspace_root,
                &[
                    "rev-list",
                    "--count",
                    &format!("{remote}..refs/heads/{}", worktree.branch),
                ],
            )
            .await
            .is_ok_and(|count| count.trim() == "0")
    }

    /// How many steps [`Self::remove`] reports for this tree.
    pub async fn removal_steps(&self, worktree: &Worktree, workspace_root: &Path) -> usize {
        let path = Path::new(&worktree.path);
        if worktree.path.is_empty() || !path.exists() {
            // The branch.
            return 1;
        }
        // The teardown commands, the tree, and the branch.
        self.teardown_steps(path, workspace_root).await + 2
    }

    /// Rename the branch once, after the title task wrote the session's title.
    ///
    /// Only while the branch has no upstream: a branch the user or the agent
    /// already pushed keeps its name. A failure is logged and the old name kept.
    pub async fn rename_branch(&self, session: SessionId, title: &str) {
        let Ok(chat) = self.sessions.get_chat_session(session).await else {
            return;
        };
        let Some(worktree) = chat.worktree else {
            return;
        };
        // A name the user typed, or a branch that existed before the session,
        // is theirs. Only a generated name follows the title.
        if !worktree.state.is_ready() || worktree.branch_source != BranchSource::Generated {
            return;
        }
        let path = PathBuf::from(&worktree.path);
        if !path.exists() || git::has_upstream(&path).await {
            return;
        }
        let prefix = match self.setting(keys::WORKTREE_BRANCH_PREFIX).await {
            Some(prefix) if !prefix.is_empty() => prefix,
            _ => keys::DEFAULT_WORKTREE_BRANCH_PREFIX.to_owned(),
        };
        let branch = format!("{prefix}{}-{}", slug(title), paths::short_id(session));
        if branch == worktree.branch {
            return;
        }
        match git::rename_branch(&path, &branch).await {
            Ok(()) => {
                if let Err(err) = self
                    .sessions
                    .set_worktree_branch(session, branch, BranchSource::Generated)
                    .await
                {
                    tracing::warn!(%session, %err, "worktree branch name was not stored");
                }
            }
            Err(err) => tracing::warn!(%session, %err, "worktree branch was not renamed"),
        }
    }

    /// Everything the approval card and the window bar show.
    pub async fn detail(&self, session: SessionId) -> Result<Detail, ServiceError> {
        let (chat, _, table) = self.context(session).await?;
        let worktree = chat
            .worktree
            .clone()
            .ok_or_else(|| ServiceError::NotFound(format!("{session} has no worktree")))?;
        let mut detail = Detail {
            worktree: worktree.clone(),
            include: Vec::new(),
            pass_env: Vec::new(),
            host_setup: false,
            sandbox_setup: false,
            host_setup_enabled: self.setting(keys::WORKTREE_HOST_SETUP).await
                != Some("off".to_owned()),
            host_commands: Vec::new(),
            host_teardown: Vec::new(),
            sandbox_commands: Vec::new(),
            sandbox_network: None,
            approved: false,
            mechanism_reason: None,
            log_path: (!worktree.path.is_empty()).then(|| {
                paths::log_path(Path::new(&worktree.path))
                    .display()
                    .to_string()
            }),
            uncommitted: 0,
            commits: 0,
            undo_available: false,
        };
        if let Some(table) = &table {
            let digest = self.digest(table).await?;
            detail.include = table.include.clone();
            detail.pass_env = table.pass_env.clone();
            detail.host_setup = table.host.is_some();
            detail.sandbox_setup = table.sandbox.is_some();
            if let Some(host) = &table.host {
                detail.host_commands = host.setup.commands();
                detail.host_teardown = host
                    .teardown
                    .as_ref()
                    .map(|teardown| teardown.commands())
                    .unwrap_or_default();
            }
            if let Some(sandbox) = &table.sandbox {
                detail.sandbox_commands = sandbox.setup.commands();
                detail.sandbox_network = Some(sandbox.network.as_str().to_owned());
            }
            detail.approved = self.approved(&digest).await;
        }
        detail.mechanism_reason = self.session_mechanism(&chat).await.pending_reason();
        if worktree.state.is_ready() {
            if let Ok(counts) = git::counts(Path::new(&worktree.path), &worktree.base).await {
                detail.uncommitted = counts.uncommitted;
                detail.commits = counts.commits;
            }
            detail.undo_available = self.undo_available(session).await;
        }
        Ok(detail)
    }

    /// Whether the session's root is its worktree, for the delete path.
    pub fn has_worktree(chat: &ChatSession) -> Option<&Worktree> {
        chat.worktree
            .as_ref()
            .filter(|worktree| worktree.state.holds_a_worktree())
    }

    /// Make a removed or merged session's tree again on its next send.
    ///
    /// It takes a slot back, so the cap applies as for a new tree. A merged
    /// session starts a fresh branch from the branch its work landed on; a
    /// removed one gets its own branch back, and its snapshot, in the build.
    async fn unpark(&self, chat: ChatSession) -> Result<Gate, ServiceError> {
        let session = chat.id;
        let mut worktree = chat
            .worktree
            .clone()
            .expect("a parked session has a worktree");
        let workspace = self.workspace(chat.workspace_id).await?;
        let root = canonical(&workspace.root);
        // No table means the defaults: the tree this session asked for is still
        // its to make again.
        let table = self
            .load(&root)
            .await?
            .unwrap_or_else(|| config::defaults(&root));
        self.check_cap(chat.workspace_id, session).await?;
        if worktree.state == WorktreeState::Merged {
            // `merged into <target> at <sha>` names where to start from.
            let target =
                merged_target(worktree.message.as_deref()).filter(|target| !target.is_empty());
            worktree.base = String::new();
            worktree.base_ref = target.unwrap_or_else(|| table.base.clone());
        }
        if worktree.path.is_empty() {
            worktree.path = paths::worktree_path(&root, session).display().to_string();
        }
        worktree.state = WorktreeState::Preparing;
        worktree.setup_phase = Some(SetupPhase::Create);
        worktree.phase_started_at = None;
        worktree.merge = None;
        worktree.message = Some(RECREATING.to_owned());
        self.sessions.set_worktree(session, worktree).await?;
        Ok(Gate::Build)
    }

    /// The sentence for the model and the transcript after a build that made a
    /// tree again. Taken once, by the runtime, when the held turn starts.
    pub fn take_note(&self, session: SessionId) -> Option<String> {
        self.notes
            .lock()
            .ok()
            .and_then(|mut notes| notes.remove(&session))
    }

    /// Take the note for the held turn and clear it from the row.
    ///
    /// The row keeps the note only until that turn starts: from then on the
    /// transcript carries it, prefixed to the user's message, and a line above
    /// the composer that never goes would keep warning about a tree that has
    /// been fine for many turns. A row whose message changed since is left
    /// alone.
    pub async fn hand_over_note(&self, session: SessionId) -> Option<String> {
        let note = self.take_note(session)?;
        if let Ok(chat) = self.sessions.get_chat_session(session).await {
            let stored = chat.worktree.as_ref().filter(|worktree| {
                worktree.state == WorktreeState::Ready
                    && worktree.message.as_deref() == Some(note.as_str())
            });
            if stored.is_some() {
                if let Err(err) = self
                    .sessions
                    .set_worktree_state(session, WorktreeState::Ready, None, None)
                    .await
                {
                    tracing::warn!(%session, %err, "the recreated note stayed on the worktree row");
                }
            }
        }
        Some(note)
    }

    fn put_note(&self, session: SessionId, note: String) {
        if let Ok(mut notes) = self.notes.lock() {
            notes.insert(session, note);
        }
    }

    /// Record the tree this session asked for when the user turned the toggle
    /// on, before its first send.
    ///
    /// The workspace needs no `[worktrees]` table: without one the tree is made
    /// from [`config::defaults`]. A workspace that cannot hold a worktree, or
    /// one at the cap, records the reason on the row. That way a full cap does
    /// not fail the create, and the user reads the same sentence they would have
    /// seen on the send.
    pub async fn request(
        &self,
        session: SessionId,
        branch: Option<String>,
    ) -> Result<(), ServiceError> {
        let chat = self.sessions.get_chat_session(session).await?;
        let workspace = self.workspace(chat.workspace_id).await?;
        let root = canonical(&workspace.root);
        let (table, configured) = match self.load(&root).await? {
            Some(table) => (table, true),
            None => (config::defaults(&root), false),
        };
        match self.plan(chat, root, table, configured, branch).await {
            Ok(_) => Ok(()),
            Err(ServiceError::Conflict(message)) => {
                self.sessions
                    .set_worktree(session, Worktree::root(message))
                    .await?;
                Ok(())
            }
            Err(err) => Err(err),
        }
    }

    /// Record the tree a first send is about to make, or why it cannot have one.
    ///
    /// A session with no record and no table works in the workspace root: rows
    /// written before the toggle existed must not sprout a tree. A table keeps
    /// the old behaviour, so those rows get the tree the table describes.
    async fn start(&self, chat: ChatSession) -> Result<Gate, ServiceError> {
        let session = chat.id;
        let workspace = self.workspace(chat.workspace_id).await?;
        let root = canonical(&workspace.root);
        let Some(table) = self.load(&root).await? else {
            self.sessions
                .set_worktree(session, Worktree::root(WORKTREE_ROOT))
                .await?;
            return Ok(Gate::Ready);
        };
        self.plan(chat, root, table, true, None).await
    }

    /// Write the preparing record a build starts from, with the branch and the
    /// base the table or the defaults named.
    ///
    /// `branch` is a name the user typed, already checked by
    /// [`Self::check_requested_branch`]. It is used as is, with no prefix.
    async fn plan(
        &self,
        chat: ChatSession,
        root: PathBuf,
        table: config::Resolved,
        configured: bool,
        branch: Option<String>,
    ) -> Result<Gate, ServiceError> {
        let session = chat.id;

        // A directory that cannot hold a worktree records that once, with the
        // reason, so no later turn retries and the user learns why.
        if let Some(reason) = refusal(&root).await {
            tracing::info!(%session, %reason, "workspace cannot hold worktrees; running in the root");
            let message = if configured {
                format!("Worktrees are on in .robi/sandbox.toml, but {reason}. This session works in the workspace root")
            } else {
                format!("This session asked for a worktree, but {reason}. It works in the workspace root")
            };
            self.sessions
                .set_worktree(session, Worktree::root(message))
                .await?;
            return Ok(Gate::Ready);
        }

        self.check_cap(chat.workspace_id, session).await?;

        let prefix = match table.branch_prefix.clone() {
            Some(prefix) => prefix,
            None => match self.setting(keys::WORKTREE_BRANCH_PREFIX).await {
                Some(prefix) if !prefix.is_empty() => prefix,
                _ => keys::DEFAULT_WORKTREE_BRANCH_PREFIX.to_owned(),
            },
        };
        let (branch, branch_source) = match branch {
            Some(name) => {
                let source = self.chosen_source(&root, &name).await;
                (name, source)
            }
            None => (
                format!("{prefix}{}", paths::short_id(session)),
                BranchSource::Generated,
            ),
        };
        let worktree = Worktree {
            path: paths::worktree_path(&root, session).display().to_string(),
            branch,
            base: String::new(),
            base_ref: table.base.clone(),
            state: WorktreeState::Preparing,
            setup_phase: Some(SetupPhase::Create),
            message: None,
            phase_started_at: None,
            merge: None,
            branch_source,
        };
        self.sessions.set_worktree(session, worktree).await?;
        Ok(Gate::Build)
    }

    async fn build_inner(&self, session: SessionId) -> Result<Preparation, BuildError> {
        let chat = self.sessions.get_chat_session(session).await?;
        let Some(mut worktree) = chat.worktree.clone().filter(|w| !w.path.is_empty()) else {
            return Err(BuildError::Failed(
                SetupPhase::Create,
                "the session has no worktree record. Start a new session".into(),
            ));
        };
        let workspace = self.workspace(chat.workspace_id).await?;
        let root = canonical(&workspace.root);
        // No table is not an error: the tree is built from the defaults. The
        // table may also have been removed since the send.
        let table = match self.load(&root).await {
            Ok(Some(table)) => table,
            Ok(None) => config::defaults(&root),
            Err(err) => return Err(BuildError::Failed(SetupPhase::Create, err.user_message())),
        };
        let path = PathBuf::from(&worktree.path);
        // Never build in, or reuse, a directory another session's row holds:
        // the two would share one checkout, one branch, and one index.
        if let Some(holder) = self.path_holder(chat.workspace_id, session, &path).await? {
            return Err(BuildError::Failed(
                SetupPhase::Create,
                format!(
                    "{} is already the worktree of {}. Start a new session for this work",
                    path.display(),
                    describe(&holder)
                ),
            ));
        }
        if let Err(err) = git::exclude_worktrees(&root).await {
            tracing::warn!(%session, %err, "the worktree directory was not added to .git/info/exclude");
        }

        let mut recreated: Option<String> = None;
        if !path.exists() {
            if let Some(parent) = path.parent() {
                let parent = parent.to_path_buf();
                blocking(move || std::fs::create_dir_all(&parent).map_err(|err| err.to_string()))
                    .await
                    .map_err(|err| {
                        BuildError::Failed(
                            SetupPhase::Create,
                            format!("could not create {}: {err}", path.display()),
                        )
                    })?;
            }
            // A tree made before has a recorded base. Making it again says what
            // it came back from, because earlier turns may name files it lost.
            let made_before = !worktree.base.is_empty();
            let log = Log::for_worktree(&path);
            log.section("create").await;
            self.progress(session, SetupPhase::Create, "git worktree add", 1, 1);
            // A stale registration from a tree deleted by hand would refuse the
            // path, and a branch from an earlier attempt would refuse `-b`.
            let _ = git::prune(&root).await;
            // A container made for an earlier tree at this path mounts a
            // directory that is gone, and every command in it fails to start.
            // The next command makes a fresh one on the new tree.
            self.drop_container(session).await;
            if let Some(holder) = checked_out_elsewhere(&root, &worktree.branch, &path).await {
                return Err(BuildError::Failed(
                    SetupPhase::Create,
                    format!(
                        "branch {} is checked out at {}. Switch that checkout to another branch, then retry",
                        worktree.branch,
                        holder.display()
                    ),
                ));
            }
            let base_ref = if worktree.base_ref.is_empty() {
                table.base.clone()
            } else {
                worktree.base_ref.clone()
            };
            let source;
            let base;
            let remote = if worktree.branch_source == BranchSource::Generated
                || git::branch_exists(&root, &worktree.branch).await
            {
                None
            } else {
                git::remote_branch(&root, &worktree.branch).await
            };
            let added = if git::branch_exists(&root, &worktree.branch).await {
                source = Source::Branch;
                base = if made_before {
                    worktree.base.clone()
                } else {
                    let commit = git::base_commit(&root, &base_ref).await.unwrap_or_default();
                    // A branch the user brought may be far from the base: count
                    // its commits from where the two split.
                    if worktree.branch_source == BranchSource::Existing && !commit.is_empty() {
                        git::merge_base(&root, &worktree.branch, &commit)
                            .await
                            .unwrap_or(commit)
                    } else {
                        commit
                    }
                };
                git::add_existing(&root, &path, &worktree.branch).await
            } else if let Some(remote) = remote {
                // A branch only the remote has: a local branch that tracks it.
                source = Source::Branch;
                let commit = git::base_commit(&root, &base_ref).await.unwrap_or_default();
                base = if commit.is_empty() {
                    git::rev_parse(&root, &remote).await.unwrap_or_default()
                } else {
                    git::merge_base(&root, &remote, &commit)
                        .await
                        .unwrap_or(commit)
                };
                git::add_tracking(&root, &path, &worktree.branch, &remote).await
            } else {
                let recorded = if made_before {
                    git::rev_parse(&root, &worktree.base).await
                } else {
                    None
                };
                match recorded {
                    Some(commit) => {
                        source = Source::BaseCommit;
                        base = commit;
                    }
                    None => {
                        source = Source::BaseRef;
                        base = match git::base_commit(&root, &base_ref).await {
                            Ok(commit) => commit,
                            // A merged session's target may be gone: fall back
                            // to the table's own base.
                            Err(_) if base_ref != table.base => {
                                git::base_commit(&root, &table.base).await.map_err(|err| {
                                    BuildError::Failed(
                                        SetupPhase::Create,
                                        format!(
                                            "base = \"{}\" in .robi/sandbox.toml: {err}",
                                            table.base
                                        ),
                                    )
                                })?
                            }
                            Err(err) => {
                                return Err(BuildError::Failed(
                                    SetupPhase::Create,
                                    format!("base = \"{}\" in .robi/sandbox.toml: {err}", base_ref),
                                ))
                            }
                        };
                    }
                }
                git::add(&root, &path, &worktree.branch, &base).await
            };
            added.map_err(|err| {
                BuildError::Failed(SetupPhase::Create, format!("git worktree add: {err}"))
            })?;
            log.line(&format!(
                "worktree at {} on {} from {} ({base})",
                path.display(),
                worktree.branch,
                base_ref
            ))
            .await;
            setup::write_marker(&path, &setup::Marker::default()).ok();

            // Uncommitted work saved when the tree was removed comes back as
            // uncommitted work.
            let snapshot_ref = paths::snapshot_ref(session);
            let mut restored = None;
            if let Some(commit) = git::rev_parse(&root, &snapshot_ref).await {
                match git::restore_snapshot(&path, &commit).await {
                    Ok(conflicts) => {
                        log.line(&format!("restored the snapshot {commit}")).await;
                        restored = Some(conflicts);
                        git::delete_ref(&root, &snapshot_ref).await;
                    }
                    Err(err) => {
                        tracing::warn!(%session, %err, "snapshot was not restored");
                        log.line(&format!("!! the snapshot {commit} was not restored: {err}"))
                            .await;
                    }
                }
            }

            if made_before {
                recreated = Some(recreate_note(
                    source,
                    &worktree.branch,
                    &base_ref,
                    restored.as_deref(),
                ));
            } else if worktree.base_ref != table.base && !worktree.base_ref.is_empty() {
                recreated = Some(format!(
                    "Started a new worktree on {} from {}, which includes this session's merged work.",
                    worktree.branch, worktree.base_ref
                ));
            }
            if !base.is_empty() {
                worktree.base = base;
            }
            worktree.base_ref = base_ref;
            self.sessions
                .set_worktree(session, worktree.clone())
                .await?;
        } else if let Err(err) = git::current_branch(&path).await {
            return Err(BuildError::Failed(
                SetupPhase::Create,
                format!(
                    "{} exists but is not a git worktree ({err}). Delete it and retry",
                    path.display()
                ),
            ));
        }
        if let Some(note) = &recreated {
            self.put_note(session, note.clone());
        }

        // A tracked file on the floor is visible here and the harness says so
        // once, rather than hiding what the repository already committed.
        let hide = crate::domain::settings::hide::parse_deny_lines_lenient(
            &self.setting(keys::PATH_DENY).await.unwrap_or_default(),
        )
        .patterns;
        match git::tracked_floor_files(&path, &hide).await {
            Ok(files) if !files.is_empty() => {
                tracing::info!(%session, files = ?files, "worktree holds tracked floor files")
            }
            Ok(_) => {}
            Err(err) => tracing::warn!(%session, %err, "could not list tracked floor files"),
        }

        if table.needs_approval() {
            let digest = self.digest(&table).await?;
            if !self.approved(&digest).await {
                self.sessions
                    .set_worktree_state(session, WorktreeState::AwaitingSetup, None, None)
                    .await?;
                return Ok(Preparation::Waiting);
            }
        }
        let prepared = self.run_setup(session, &worktree, &root, &table).await?;
        if let (Preparation::Ready, Some(note)) = (prepared, recreated) {
            // The chip and the header show what the tree came back from.
            let _ = self
                .sessions
                .set_worktree_state(session, WorktreeState::Ready, None, Some(note))
                .await;
        }
        Ok(prepared)
    }

    /// Copy `include`, then run the host half, then the sandbox half.
    async fn run_setup(
        &self,
        session: SessionId,
        worktree: &Worktree,
        workspace_root: &Path,
        table: &config::Resolved,
    ) -> Result<Preparation, BuildError> {
        let path = PathBuf::from(&worktree.path);
        let log = Log::for_worktree(&path);
        let host_on = self.setting(keys::WORKTREE_HOST_SETUP).await != Some("off".to_owned());
        let path_entries = self.setting(keys::PATH_ENTRIES).await.unwrap_or_default();
        let login_path = blocking(|| Ok(crate::agent::sandbox::login_path()))
            .await
            .unwrap_or_default();
        let env = setup::environment(&setup::Environment {
            home: &self.home,
            root: workspace_root,
            worktree: &path,
            branch: &worktree.branch,
            session,
            pass_env: &table.pass_env,
            path_entries: &path_entries,
            login_path: &login_path,
        });

        // `include` copies before any setup, so a setup step can adjust what it
        // finds. It needs the approval too, so it runs here and not at create.
        if !table.include.is_empty() {
            log.section("include").await;
            self.progress(
                session,
                SetupPhase::Create,
                &format!("copy {}", table.include.join(", ")),
                1,
                1,
            );
            let entries = table.include.clone();
            let workspace_root = workspace_root.to_path_buf();
            let target = path.clone();
            let copied = blocking(move || {
                include::copy_all(&workspace_root, &target, &entries).map_err(|err| err.to_string())
            })
            .await
            .map_err(|err| BuildError::Failed(SetupPhase::Create, format!("include: {err}")))?;
            log.line(&format!("copied {copied:?}")).await;
        }

        let mut note = None;
        if let Some(host) = &table.host {
            if host_on {
                self.sessions
                    .set_worktree_state(
                        session,
                        WorktreeState::Preparing,
                        Some(SetupPhase::Host),
                        None,
                    )
                    .await?;
                log.section("host setup").await;
                let commands = host.setup.commands();
                let total = commands.len();
                let on_step = |index: usize, command: &str| {
                    self.progress(session, SetupPhase::Host, command, index, total);
                };
                setup::run(
                    &path,
                    &commands,
                    env.clone(),
                    host.timeout,
                    &Hooks {
                        table: "[worktrees.host]",
                        log: Some(&log),
                        on_step: Some(&on_step),
                    },
                )
                .await
                .map_err(|message| BuildError::Failed(SetupPhase::Host, message))?;
                setup::write_marker(
                    &path,
                    &setup::Marker {
                        host_setup_ran: true,
                    },
                )
                .ok();
            } else {
                let skipped = "host setup skipped: worktree_host_setup is off on this machine";
                log.line(skipped).await;
                note = Some(skipped.to_owned());
            }
        }

        if let Some(sandbox) = &table.sandbox {
            self.sessions
                .set_worktree_state(
                    session,
                    WorktreeState::Preparing,
                    Some(SetupPhase::Sandbox),
                    None,
                )
                .await?;
            log.section("sandbox setup").await;
            self.run_sandbox(
                session,
                workspace_root,
                &path,
                sandbox,
                env,
                &log,
                "[worktrees.sandbox]",
            )
            .await
            .map_err(|message| BuildError::Failed(SetupPhase::Sandbox, message))?;
        }

        self.sessions
            .set_worktree_state(session, WorktreeState::Ready, None, note)
            .await?;
        Ok(Preparation::Ready)
    }

    /// Run the sandbox half in the session's own sandbox.
    ///
    /// Same mechanism, same floor, and the same read-write profile the agent's
    /// shell will use on the worktree. It differs in two ways the table names:
    /// the network follows `[worktrees.sandbox] network`, and the main checkout
    /// is readable, so a step can still read `$ROBI_ROOT_PATH`.
    /// Remove the session's sandbox container, if it has one. Called whenever
    /// the session's tree is made or removed: a container mounts the tree's
    /// directory when it is created, and does not follow a directory that is
    /// deleted and made again at the same path.
    pub(super) async fn drop_container(&self, session: SessionId) {
        #[cfg(test)]
        tests::DROPPED_CONTAINERS
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(session);
        crate::agent::sandbox::container::Registry::global()
            .release(session)
            .await;
        // A microVM shares the tree through virtio-fs, which does not follow a
        // directory made again at the same path either.
        crate::agent::sandbox::microvm::Registry::global()
            .release(session)
            .await;
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn run_sandbox(
        &self,
        session: SessionId,
        workspace_root: &Path,
        worktree: &Path,
        sandbox: &config::Sandbox,
        env: Vec<(String, String)>,
        log: &Log,
        table: &str,
    ) -> Result<(), String> {
        let temp_dir =
            std::env::temp_dir().join(format!("robi-setup-{}", paths::short_id(session)));
        let create = temp_dir.clone();
        blocking(move || std::fs::create_dir_all(&create).map_err(|err| err.to_string()))
            .await
            .map_err(|err| format!("create temp: {err}"))?;
        let home = self.home.clone();
        let toolchain = blocking(move || Ok(crate::agent::sandbox::toolchain_reads(&home)))
            .await
            .map_err(|err| format!("toolchain: {err}"))?;
        let deny = deny_lines(
            &self.home,
            &self.setting(keys::PATH_DENY).await.unwrap_or_default(),
        )
        .await;
        let profile = Profile {
            sandboxed: true,
            write: WriteAccess::ReadWrite,
            workspace: worktree.to_path_buf(),
            // The tree's own files are open, as they are to the agent.
            workspace_floor: false,
            home: self.home.clone(),
            temp_dir: temp_dir.clone(),
            cwd: worktree.to_path_buf(),
            network: match sandbox.network {
                config::SandboxNetwork::Unrestricted => NetworkMode::Unrestricted,
                config::SandboxNetwork::Deny => NetworkMode::Deny,
            },
            env,
            toolchain_reads: toolchain,
            // Read access to the main checkout, so a step can copy from it.
            wide_reads: vec![workspace_root.to_path_buf()],
            wide_writes: Vec::new(),
            extra_writes: Vec::new(),
            protected_read_files: Vec::new(),
            protected_write_files: Vec::new(),
            protected_read_dirs: Vec::new(),
            protected_write_dirs: Vec::new(),
            // `path_deny`'s literal paths, as for every session.
            deny_reads: deny.paths.clone(),
            deny_writes: deny.paths,
            // `path_deny`'s patterns, for the main checkout: the tree's own floor
            // is open, and a pattern anchored to the tree names nothing outside it.
            hide_patterns: deny.patterns,
        };
        let project_files_on = self
            .setting(keys::SANDBOX_PROJECT_FILES)
            .await
            .is_some_and(|value| value == keys::PROJECT_FILES_ON);
        // The session's own mechanism, so setup and the turn that follows run in
        // one sandbox. A Default session stores the value here: setup is the
        // first command that runs, and `approve` already granted the declaration
        // when the card showed one. A declaration still waiting for approval is
        // not stored, because the global value is what actually runs.
        let mechanism = match self.sessions.get_chat_session(session).await {
            Ok(chat) => {
                let mechanism = self.session_mechanism(&chat).await;
                if mechanism.is_stored() || mechanism.pending_reason().is_some() {
                    mechanism.effective()
                } else {
                    self.sessions
                        .store_sandbox_mechanism(session, mechanism.effective())
                        .await
                        .map_err(|err| format!("the sandbox could not be stored: {err}"))?
                }
            }
            Err(err) => {
                tracing::warn!(%session, %err, "the session could not be read for setup");
                crate::agent::sandbox::project_mechanism::resolve(
                    self.settings.as_deref(),
                    workspace_root,
                    project_files_on,
                )
                .await
                .effective()
            }
        };
        let registry = crate::agent::sandbox::container::Registry::global();
        let commands = sandbox.setup.commands();
        let total = commands.len();
        let mut result = Ok(());
        for (index, command) in commands.iter().enumerate() {
            self.progress(session, SetupPhase::Sandbox, command, index + 1, total);
            let launch = crate::agent::sandbox::Launch::new(
                &profile,
                command,
                tokio_util::sync::CancellationToken::new(),
                sandbox.timeout,
                session,
            )
            .with_settings(self.settings.as_deref(), project_files_on)
            .with_project_dir(workspace_root)
            .with_mechanism(mechanism)
            .with_registry(registry)
            .with_microvm_registry(crate::agent::sandbox::microvm::Registry::global());
            let outcome = crate::agent::sandbox::launch(launch).await;
            log.command(command, &outcome).await;
            match &outcome {
                Ok(output) if output.exit_code == 0 && !output.killed => {}
                _ => {
                    result = Err(setup::failure_message(
                        command,
                        &outcome,
                        sandbox.timeout,
                        table,
                    ));
                    break;
                }
            }
        }
        let remove = temp_dir;
        let _ =
            blocking(move || std::fs::remove_dir_all(&remove).map_err(|err| err.to_string())).await;
        result
    }

    /// Announce a step. Progress only: nothing is stored.
    pub(super) fn progress(
        &self,
        session: SessionId,
        phase: SetupPhase,
        command: &str,
        index: usize,
        total: usize,
    ) {
        self.sessions.publish_worktree_progress(
            session,
            &WorktreeProgress {
                phase: phase.as_str(),
                command: command.to_owned(),
                index,
                total,
                started_at: chrono::Utc::now(),
            },
        );
    }

    /// Read `[worktrees]`. A bad table is refused with the file's name, as a
    /// conflict, so the composer shows the sentence without a `Bad request`
    /// prefix.
    pub(super) async fn load(&self, root: &Path) -> Result<Option<config::Resolved>, ServiceError> {
        let root = root.to_path_buf();
        crate::agent::blocking::call(move || config::load(&root))
            .await
            .map_err(|err| {
                tracing::warn!(%err, "blocking work failed");
                ServiceError::Unknown
            })?
            .map_err(|err| ServiceError::Conflict(format!(".robi/sandbox.toml: {err}")))
    }

    /// Run the approved teardown, reporting each command. Returns a warning
    /// when it failed; the removal goes on either way.
    pub(super) async fn teardown(
        &self,
        worktree: &Path,
        workspace_root: &Path,
        progress: &CleanupProgress,
    ) -> Option<String> {
        let teardown = self.planned_teardown(worktree, workspace_root).await?;
        let on_step = |_: usize, command: &str| {
            progress.step(CleanupStep::Teardown, Some(command));
        };
        let hooks = Hooks {
            on_step: Some(&on_step),
            ..Hooks::quiet("[worktrees.host]")
        };
        match setup::run(
            worktree,
            &teardown.commands,
            teardown.env,
            teardown.timeout,
            &hooks,
        )
        .await
        {
            Ok(_) => None,
            Err(err) => {
                tracing::warn!(%err, "teardown failed");
                Some(format!("The worktree teardown failed: {err}"))
            }
        }
    }

    /// How many commands [`Self::teardown`] would run.
    pub(super) async fn teardown_steps(&self, worktree: &Path, workspace_root: &Path) -> usize {
        self.planned_teardown(worktree, workspace_root)
            .await
            .map_or(0, |teardown| teardown.commands.len())
    }

    /// The teardown due for this tree: the host setup ran, the table still has
    /// a teardown, and it is the one the user approved.
    async fn planned_teardown(&self, worktree: &Path, workspace_root: &Path) -> Option<Teardown> {
        if self.setting(keys::WORKTREE_HOST_SETUP).await == Some("off".to_owned()) {
            return None;
        }
        let marker = setup::read_marker(worktree);
        if !marker.host_setup_ran {
            return None;
        }
        let root = workspace_root.to_path_buf();
        let table = match crate::agent::blocking::call(move || config::load(&root)).await {
            Ok(Ok(Some(table))) => table,
            _ => return None,
        };
        let host = table.host.as_ref()?;
        let teardown = host.teardown.as_ref()?;
        // A teardown edited since the approval is not run: the digest the user
        // agreed to is not this one.
        let digest = self.digest(&table).await.ok()?;
        if !self.approved(&digest).await {
            tracing::warn!("teardown skipped: the setup changed since it was approved");
            return None;
        }
        let branch = worktree
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path_entries = self.setting(keys::PATH_ENTRIES).await.unwrap_or_default();
        let login_path = blocking(|| Ok(crate::agent::sandbox::login_path()))
            .await
            .unwrap_or_default();
        let env = setup::environment(&setup::Environment {
            home: &self.home,
            root: workspace_root,
            worktree,
            branch: &branch,
            session: SessionId::new(),
            pass_env: &table.pass_env,
            path_entries: &path_entries,
            login_path: &login_path,
        });
        Some(Teardown {
            commands: teardown.commands(),
            env,
            timeout: host.timeout,
        })
    }

    pub(super) async fn check_cap(
        &self,
        workspace: WorkspaceId,
        session: SessionId,
    ) -> Result<(), ServiceError> {
        let max = match self.setting(keys::WORKTREE_MAX_PER_WORKSPACE).await {
            Some(value) => keys::parse_bounded(
                Some(&value),
                keys::DEFAULT_WORKTREE_MAX_PER_WORKSPACE
                    .parse()
                    .unwrap_or(8),
                keys::WORKTREE_MAX_LIMIT,
            ),
            None => keys::DEFAULT_WORKTREE_MAX_PER_WORKSPACE
                .parse()
                .unwrap_or(8),
        };
        let sessions = self
            .sessions
            .repository
            .list_chat_sessions(Some(workspace))
            .await?;
        let live: Vec<&ChatSession> = sessions
            .iter()
            .filter(|chat| chat.id != session && chat.deleting_at.is_none())
            .filter(|chat| {
                chat.worktree
                    .as_ref()
                    .is_some_and(|worktree| worktree.state.holds_a_worktree())
            })
            .collect();
        if (live.len() as u32) < max {
            return Ok(());
        }
        let oldest = live
            .iter()
            .min_by_key(|chat| chat.last_used_at)
            .map(|chat| chat.id)
            .filter(|id| {
                !sessions.iter().any(|chat| {
                    chat.id == *id
                        && chat.turn_display
                            == crate::domain::chat_session::model::TurnDisplay::Pending
                })
            });
        Err(ServiceError::Conflict(cap_message(
            max,
            oldest.and_then(|id| sessions.iter().find(|chat| chat.id == id)),
        )))
    }

    /// Another session in the workspace whose tree is, or will be, at `path`.
    ///
    /// Only rows that hold a tree count: a removed or merged row frees its
    /// directory, and its own build is checked the same way if it comes back.
    pub(super) async fn path_holder(
        &self,
        workspace: WorkspaceId,
        session: SessionId,
        path: &Path,
    ) -> Result<Option<ChatSession>, ServiceError> {
        let wanted = normalise(path);
        let sessions = self
            .sessions
            .repository
            .list_chat_sessions(Some(workspace))
            .await?;
        Ok(sessions.into_iter().find(|chat| {
            chat.id != session
                && chat.worktree.as_ref().is_some_and(|worktree| {
                    worktree.state.holds_a_worktree()
                        && !worktree.path.is_empty()
                        && normalise(Path::new(&worktree.path)) == wanted
                })
        }))
    }

    pub(super) async fn context(
        &self,
        session: SessionId,
    ) -> Result<(ChatSession, PathBuf, Option<config::Resolved>), ServiceError> {
        let chat = self.sessions.get_chat_session(session).await?;
        let workspace = self.workspace(chat.workspace_id).await?;
        let root = canonical(&workspace.root);
        let table = self.load(&root).await?;
        Ok((chat, root, table))
    }

    pub(super) async fn workspace(&self, id: WorkspaceId) -> Result<Workspace, ServiceError> {
        self.sessions
            .workspaces
            .get_workspace(id)
            .await?
            .ok_or_else(|| ServiceError::NotFound(id.to_string()))
    }

    pub(super) async fn digest(&self, table: &config::Resolved) -> Result<String, ServiceError> {
        let table = table.clone();
        crate::agent::blocking::call(move || table.digest())
            .await
            .map_err(|err| {
                tracing::warn!(%err, "blocking work failed");
                ServiceError::Unknown
            })?
            .map_err(|err| ServiceError::BadRequest(err.to_string()))
    }

    pub(super) async fn approved(&self, digest: &str) -> bool {
        match self.setting(keys::WORKTREE_SETUP_GRANTS).await {
            Some(stored) => project_files::granted(&stored, digest),
            None => false,
        }
    }

    pub(super) async fn store_grant(&self, digest: &str) -> Result<(), ServiceError> {
        let Some(settings) = &self.settings else {
            return Ok(());
        };
        let stored = self
            .setting(keys::WORKTREE_SETUP_GRANTS)
            .await
            .unwrap_or_default();
        settings
            .set(
                keys::WORKTREE_SETUP_GRANTS,
                project_files::with_grant(&stored, digest),
                false,
            )
            .await
    }

    /// The workspace's `mechanism` view for this session's workspace.
    ///
    /// Read from the main checkout, not the worktree, like the shell tool does.
    pub(super) async fn workspace_mechanism(
        &self,
        chat: &ChatSession,
    ) -> crate::agent::sandbox::project_mechanism::WorkspaceMechanism {
        let root = match self.workspace(chat.workspace_id).await {
            Ok(workspace) => canonical(&workspace.root),
            Err(err) => {
                tracing::warn!(session = %chat.id, %err, "workspace read failed");
                return crate::agent::sandbox::project_mechanism::WorkspaceMechanism::global(
                    crate::domain::settings::Mechanism::Os,
                );
            }
        };
        let project_files_on = self
            .setting(keys::SANDBOX_PROJECT_FILES)
            .await
            .is_some_and(|value| value == keys::PROJECT_FILES_ON);
        crate::agent::sandbox::project_mechanism::resolve(
            self.settings.as_deref(),
            &root,
            project_files_on,
        )
        .await
    }

    /// What this session's sandbox is: stored, or the workspace view.
    pub(super) async fn session_mechanism(
        &self,
        chat: &ChatSession,
    ) -> crate::agent::sandbox::session_mechanism::SessionMechanism {
        use crate::agent::sandbox::session_mechanism::SessionMechanism;
        match chat.sandbox.mechanism {
            Some(mechanism) => SessionMechanism::Stored(mechanism),
            None => SessionMechanism::Pending(self.workspace_mechanism(chat).await),
        }
    }

    pub(crate) async fn setting(&self, key: &str) -> Option<String> {
        let settings = self.settings.as_ref()?;
        match settings.get(key).await {
            Ok(setting) => setting.map(|setting| setting.value),
            Err(err) => {
                tracing::warn!(%key, %err, "setting read failed");
                None
            }
        }
    }
}

/// A path compared as git and the row write it: canonical when it exists.
fn normalise(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// A session as the user knows it: its title, or `session <short id>`.
fn describe(chat: &ChatSession) -> String {
    match chat.title.as_deref().filter(|title| !title.is_empty()) {
        Some(title) => format!("session \"{title}\""),
        None => format!("session {}", paths::short_id(chat.id)),
    }
}

pub(super) fn canonical(root: &str) -> PathBuf {
    let root = PathBuf::from(root);
    root.canonicalize().unwrap_or(root)
}

/// The refusal for a session whose tree is on its way out.
pub(super) fn removing() -> ServiceError {
    ServiceError::Conflict("the worktree is being removed. Wait for it to finish".into())
}

/// How many commits the session's branch holds beyond its base. A count that
/// cannot be read for a branch that exists is one, so the branch is kept.
async fn commits_to_keep(workspace_root: &Path, worktree: &Worktree) -> usize {
    if worktree.branch.is_empty()
        || worktree.base.is_empty()
        || !git::branch_exists(workspace_root, &worktree.branch).await
    {
        return 0;
    }
    git::branch_commits(workspace_root, &worktree.base, &worktree.branch)
        .await
        .unwrap_or(1)
}

/// Delete the marker and the setup log kept beside a tree.
pub(super) async fn remove_sidecars(worktree: &Path) {
    let files = [paths::marker_path(worktree), paths::log_path(worktree)];
    let _ = crate::agent::blocking::call(move || {
        for file in files {
            let _ = std::fs::remove_file(file);
        }
    })
    .await;
}

/// Run blocking filesystem work off the async workers, flattening both errors.
/// `path_deny`, with its literal paths absolute and canonical.
struct Deny {
    paths: Vec<PathBuf>,
    patterns: Vec<crate::domain::settings::hide::HidePattern>,
}

async fn deny_lines(home: &Path, value: &str) -> Deny {
    let lines = crate::domain::settings::hide::parse_deny_lines_lenient(value);
    let home = home.to_path_buf();
    let raw = lines.paths;
    let paths = blocking(move || {
        Ok(raw
            .iter()
            .map(|line| {
                let path = match line.strip_prefix("~/") {
                    Some(rest) => home.join(rest),
                    None => PathBuf::from(line),
                };
                path.canonicalize().unwrap_or(path)
            })
            .collect())
    })
    .await
    .unwrap_or_default();
    Deny {
        paths,
        patterns: lines.patterns,
    }
}

pub(super) async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    crate::agent::blocking::call(work).await?
}

/// Why a workspace cannot hold worktrees, as the end of a sentence, or `None`.
pub(super) async fn refusal(root: &Path) -> Option<String> {
    if git::has_submodules(root) {
        return Some("the repository uses submodules, which worktrees do not support".into());
    }
    match git::toplevel(root).await {
        Err(_) => Some("this workspace is not a git repository".into()),
        Ok(top) if top != root => Some(format!(
            "this workspace is a subdirectory of the repository at {}",
            top.display()
        )),
        Ok(_) => None,
    }
}

/// Where a tree made again came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The session's own branch, which outlived the tree.
    Branch,
    /// The branch was gone; the commit the tree first started from.
    BaseCommit,
    /// Neither was there; the base ref, as a new tree would.
    BaseRef,
}

/// The line the model and the transcript get after a tree is made again.
fn recreate_note(
    source: Source,
    branch: &str,
    base_ref: &str,
    restored: Option<&[String]>,
) -> String {
    let saved = match restored {
        Some([]) => " The uncommitted changes saved when it was removed are restored.".to_owned(),
        Some(conflicts) => format!(
            " The uncommitted changes saved when it was removed are restored, with conflict markers in {}.",
            conflicts.join(", ")
        ),
        None => String::new(),
    };
    match source {
        Source::Branch => format!(
            "This session's worktree was not on disk and was made again from branch {branch}.{}",
            if restored.is_some() {
                saved
            } else {
                " Uncommitted changes from before were lost.".to_owned()
            }
        ),
        Source::BaseCommit => format!(
            "This session's worktree was not on disk and branch {branch} was gone. It was made again from the commit this session started from; earlier work in this session is not in the tree.{saved}"
        ),
        Source::BaseRef => format!(
            "This session's worktree was not on disk and branch {branch} was gone. A new branch was started from {base_ref}; earlier work in this session is not in the tree.{saved}"
        ),
    }
}

/// The row's message while a tree that existed before is made again. The front
/// ends title the setup card **Recreating worktree** on it.
pub const RECREATING: &str = "recreating the worktree";

/// The target a `merged` message names, `merged into <target> at <sha>`.
pub fn merged_target(message: Option<&str>) -> Option<String> {
    let rest = message?.strip_prefix("merged into ")?;
    let (target, _) = rest.split_once(" at ")?;
    Some(target.to_owned())
}

/// Where `branch` is checked out, if anywhere but `path`.
async fn checked_out_elsewhere(root: &Path, branch: &str, path: &Path) -> Option<PathBuf> {
    git::worktree_list(root)
        .await
        .ok()?
        .into_iter()
        .find(|entry| {
            !entry.prunable && entry.branch.as_deref() == Some(branch) && entry.path != path
        })
        .map(|entry| entry.path)
}

/// A title reduced to a branch-safe slug, capped at 40 characters.
///
/// Runs of anything but `a-z0-9` become one `-`, and the ends are trimmed. The
/// short id is appended by the caller, so two sessions titled the same never
/// collide.
pub fn slug(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut last_dash = true;
    for ch in title.chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    let cut: String = trimmed.chars().take(40).collect();
    let cut = cut.trim_end_matches('-');
    if cut.is_empty() {
        "session".to_owned()
    } else {
        cut.to_owned()
    }
}

/// The refusal when a workspace is at `worktree_max_per_workspace`: what to
/// delete, by the title the reader sees in the list, and the setting to raise.
fn cap_message(max: u32, oldest: Option<&ChatSession>) -> String {
    let delete = match oldest {
        Some(chat) => match chat.title.as_deref().map(str::trim) {
            Some(title) if !title.is_empty() => {
                format!("delete a session that has one, such as \"{title}\"")
            }
            _ => format!(
                "delete a session that has one, such as the untitled session {}",
                paths::short_id(chat.id)
            ),
        },
        None => "delete a session that has one".to_owned(),
    };
    format!(
        "This workspace already has {max} session worktrees ({max} of {max} in use), the most worktree_max_per_workspace allows. To start another, remove or merge one from Worktrees in the sidebar (/worktrees in the terminal), {delete}, or raise worktree_max_per_workspace in ~/.robi/config.toml (up to {}).",
        keys::WORKTREE_MAX_LIMIT
    )
}

/// The setup a session's table would run, for the approval card.
pub fn setup_summary(table: &config::Resolved) -> (bool, bool, bool) {
    (
        table.host.is_some(),
        table.sandbox.is_some(),
        !table.include.is_empty(),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    /// Every session [`Worktrees::drop_container`] was called for, in tests.
    pub(crate) static DROPPED_CONTAINERS: std::sync::Mutex<Vec<SessionId>> =
        std::sync::Mutex::new(Vec::new());

    use super::*;

    #[test]
    fn a_title_becomes_a_branch_slug() {
        assert_eq!(slug("Fix the login form!"), "fix-the-login-form");
        assert_eq!(slug("  ---  "), "session");
        assert_eq!(slug(&"a".repeat(60)).len(), 40);
    }

    #[test]
    fn a_removed_or_root_worktree_is_not_removed_again() {
        let mut chat = ChatSession {
            deleting_at: None,
            id: SessionId::new(),
            workspace_id: WorkspaceId::new(),
            title: None,
            path_rules: Default::default(),
            allow_hosts: Vec::new(),
            mcp_allows: Vec::new(),
            mode: crate::domain::chat_session::model::AgentMode::Agent,
            model_config: Default::default(),
            turn_display: Default::default(),
            worktree: Some(Worktree {
                path: "/gone".into(),
                branch: "robi/1".into(),
                base: "0".into(),
                base_ref: "HEAD".into(),
                state: WorktreeState::Removed,
                setup_phase: None,
                message: None,
                phase_started_at: None,
                merge: None,
                branch_source: Default::default(),
            }),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            last_used_at: chrono::Utc::now(),
            sandbox: Default::default(),
        };
        assert!(Worktrees::has_worktree(&chat).is_none());
        chat.worktree.as_mut().unwrap().state = WorktreeState::Ready;
        assert!(Worktrees::has_worktree(&chat).is_some());
    }

    #[test]
    fn the_cap_refusal_names_a_session_by_title_and_the_setting() {
        let mut chat = ChatSession {
            deleting_at: None,
            id: SessionId::new(),
            workspace_id: WorkspaceId::new(),
            title: Some("Fix the login form".into()),
            path_rules: Default::default(),
            allow_hosts: Vec::new(),
            mcp_allows: Vec::new(),
            mode: crate::domain::chat_session::model::AgentMode::Agent,
            model_config: Default::default(),
            turn_display: Default::default(),
            worktree: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            last_used_at: chrono::Utc::now(),
            sandbox: Default::default(),
        };
        let message = cap_message(8, Some(&chat));
        assert!(
            message.contains("already has 8 session worktrees"),
            "{message}"
        );
        assert!(
            message.contains("such as \"Fix the login form\""),
            "{message}"
        );
        assert!(
            message.contains("worktree_max_per_workspace in ~/.robi/config.toml (up to 64)"),
            "{message}"
        );

        chat.title = None;
        let untitled = cap_message(8, Some(&chat));
        assert!(untitled.contains(&format!("untitled session {}", paths::short_id(chat.id))));
    }

    pub(crate) mod build {
        use super::*;
        use crate::adapters::{
            chat_session::repo::SqliteChatSessionRepository, sqlite,
            workspace::repo::SqliteWorkspaceRepository,
        };
        use crate::domain::chat_session::lease::MemoryLocks;
        use crate::domain::chat_session::model::{AgentMode, CreateChatSessionCommand};
        use crate::domain::settings::memory::MemorySettingsStore;
        use crate::domain::workspace::service::WorkspaceService;
        use std::process::Command;

        pub(crate) fn git(cwd: &Path, args: &[&str]) {
            let out = Command::new("git")
                .args(args)
                .current_dir(cwd)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }

        /// A repository with one commit and the given `[worktrees]` table.
        pub(crate) fn repo(name: &str, table: &str) -> PathBuf {
            let root = std::env::current_dir()
                .unwrap()
                .join("target")
                .join("worktree-service-tests")
                .join(name);
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join(".robi")).unwrap();
            git(&root, &["init", "-q"]);
            git(&root, &["config", "user.email", "test@example.com"]);
            git(&root, &["config", "user.name", "Test"]);
            std::fs::write(root.join("a.txt"), "one\n").unwrap();
            std::fs::write(root.join("config.local"), "secret\n").unwrap();
            git(&root, &["add", "a.txt"]);
            git(&root, &["commit", "-qm", "one"]);
            write_table(&root, table);
            root.canonicalize().unwrap()
        }

        pub(crate) fn write_table(root: &Path, table: &str) {
            std::fs::write(root.join(".robi/sandbox.toml"), table).unwrap();
        }

        pub(crate) async fn harness(root: &Path) -> (Worktrees, SessionId) {
            let url = format!(
                "sqlite://file:robi-worktree-{}?mode=memory&cache=shared",
                uuid::Uuid::now_v7().simple()
            );
            let pool = Arc::new(sqlite::init_pool(&url).await.unwrap());
            let workspaces = Arc::new(SqliteWorkspaceRepository::new(Arc::clone(&pool)));
            let opened = WorkspaceService {
                repository: workspaces.clone(),
                asset_cleaner: None,
            }
            .open_workspace(root.to_str().unwrap())
            .await
            .unwrap();
            let sessions = Arc::new(ChatSessionService {
                locks: Arc::new(MemoryLocks::new()),
                repository: Arc::new(SqliteChatSessionRepository::new(Arc::clone(&pool))),
                workspaces,
                events: None,
                session_cleaner: None,
            });
            let chat = sessions
                .create_chat_session(CreateChatSessionCommand {
                    workspace_id: opened.workspace.id,
                    title: None,
                    mode: AgentMode::Agent,
                    model_config: Default::default(),
                    sandbox_mechanism: None,
                })
                .await
                .unwrap();
            let worktrees = Worktrees {
                sessions,
                settings: Some(Arc::new(MemorySettingsStore::new())),
                home: std::env::temp_dir(),
                notes: Default::default(),
                hook_failures: Default::default(),
                change_requests: None,
            };
            (worktrees, chat.id)
        }

        /// The setup card names a pending `mechanism`, and approving the card
        /// stores it before setup runs, so setup and the first turn agree.
        #[tokio::test]
        async fn the_setup_card_names_a_pending_mechanism_and_approval_stores_it() {
            use crate::domain::settings::{keys, Mechanism};
            let root = repo(
                "mechanism",
                "[worktrees]\n[worktrees.sandbox]\nsetup = [\"true\"]\n",
            );
            write_table(&root, "mechanism = \"container\"\n");
            let (worktrees, session) = harness(&root).await;
            let store = worktrees.settings.as_ref().unwrap();
            store
                .set(keys::SANDBOX_MECHANISM, "os".to_owned(), false)
                .await
                .unwrap();
            store
                .set(
                    keys::SANDBOX_PROJECT_FILES,
                    keys::PROJECT_FILES_ON.to_owned(),
                    false,
                )
                .await
                .unwrap();

            worktrees.request(session, None).await.unwrap();
            worktrees.build(session).await.unwrap();
            let detail = worktrees.detail(session).await.unwrap();
            let reason = detail.mechanism_reason.expect("the mechanism reason");
            assert!(reason.contains("container"), "{reason}");
            assert_eq!(
                worktrees
                    .sessions
                    .get_chat_session(session)
                    .await
                    .unwrap()
                    .sandbox
                    .mechanism,
                None,
                "nothing is stored until the card is answered"
            );

            worktrees.approve(session).await.unwrap();
            let stored = worktrees
                .sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .sandbox;
            assert_eq!(stored.mechanism, Some(Mechanism::Container));
            assert_eq!(
                stored.source,
                crate::domain::chat_session::model::SandboxSource::Default
            );
            assert_eq!(
                worktrees.detail(session).await.unwrap().mechanism_reason,
                None,
                "the question is gone once answered"
            );
        }

        /// A declaration nobody has to approve is stored without a card, which
        /// is what keeps setup and the turn in one sandbox.
        #[tokio::test]
        async fn a_setup_with_no_pending_declaration_stores_the_global_value() {
            use crate::domain::settings::{keys, Mechanism};
            let root = repo(
                "no-declaration",
                "[worktrees]\n[worktrees.sandbox]\nsetup = [\"true\"]\n",
            );
            let (worktrees, session) = harness(&root).await;
            worktrees
                .settings
                .as_ref()
                .unwrap()
                .set(keys::SANDBOX_MECHANISM, "container".to_owned(), false)
                .await
                .unwrap();

            worktrees.request(session, None).await.unwrap();
            // The setup's own digest needs approval either way; with no
            // declaration there is nothing extra on the card.
            assert_eq!(
                worktrees.build(session).await.unwrap(),
                Preparation::Waiting
            );
            let detail = worktrees.detail(session).await.unwrap();
            assert_eq!(detail.mechanism_reason, None);
            assert!(detail.sandbox_setup, "the tree has a sandbox step");
            worktrees.approve(session).await.unwrap();
            let stored = worktrees
                .sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .sandbox
                .mechanism;
            assert_eq!(stored, Some(Mechanism::Container));
        }

        pub(crate) async fn row(worktrees: &Worktrees, session: SessionId) -> Worktree {
            worktrees
                .sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .worktree
                .expect("a worktree row")
        }

        #[tokio::test]
        async fn a_failing_host_setup_is_stored_with_its_output_and_a_retry_reuses_the_tree() {
            let root = repo(
                "host-fails",
                "[worktrees]\ninclude = [\"config.local\"]\n\n[worktrees.host]\nsetup = [\"echo it broke >&2; exit 4\"]\n",
            );
            let (worktrees, session) = harness(&root).await;

            assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
            let started = row(&worktrees, session).await;
            assert_eq!(started.state, WorktreeState::Preparing);
            assert_eq!(started.setup_phase, Some(SetupPhase::Create));
            assert_eq!(
                PathBuf::from(&started.path),
                root.join(".robi/worktrees").join(paths::short_id(session))
            );

            // Made, then held for approval; `include` waits for it too.
            assert_eq!(
                worktrees.build(session).await.unwrap(),
                Preparation::Waiting
            );
            let waiting = row(&worktrees, session).await;
            assert_eq!(waiting.state, WorktreeState::AwaitingSetup);
            let tree = PathBuf::from(&waiting.path);
            assert!(tree.join("a.txt").exists());
            assert!(
                !tree.join("config.local").exists(),
                "include ran before approval"
            );
            let exclude = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
            assert!(exclude.contains(paths::EXCLUDE_LINE));

            assert_eq!(worktrees.approve(session).await.unwrap(), Gate::Build);
            assert_eq!(
                worktrees.build(session).await.unwrap(),
                Preparation::Waiting
            );
            let failed = row(&worktrees, session).await;
            assert_eq!(failed.state, WorktreeState::SetupFailed);
            assert_eq!(failed.setup_phase, Some(SetupPhase::Host));
            let message = failed.message.unwrap();
            assert!(
                message.starts_with("`echo it broke >&2; exit 4` exited with 4"),
                "{message}"
            );
            assert!(message.ends_with("it broke"), "{message}");
            assert!(
                tree.join("config.local").exists(),
                "include ran after approval"
            );
            let log = std::fs::read_to_string(paths::log_path(&tree)).unwrap();
            assert!(log.contains("== host setup"), "{log}");
            assert!(log.contains("-> exit 4"), "{log}");

            // Fix the table and retry: a new digest needs a new approval, and
            // the build reuses the tree it already made.
            write_table(
                &root,
                "[worktrees]\n\n[worktrees.host]\nsetup = [\"touch ready\"]\n",
            );
            assert_eq!(worktrees.retry(session).await.unwrap(), Gate::Waiting);
            assert_eq!(worktrees.approve(session).await.unwrap(), Gate::Build);
            assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
            let ready = row(&worktrees, session).await;
            assert_eq!(ready.state, WorktreeState::Ready);
            assert_eq!(ready.message, None);
            assert!(tree.join("ready").exists());
        }

        /// A session whose row names a directory another session's tree is
        /// in fails its build, and leaves that tree and its branch alone.
        #[tokio::test]
        async fn a_session_never_builds_in_another_sessions_tree() {
            let root = repo("shared-path", "[worktrees]\n");
            let (worktrees, first) = harness(&root).await;
            assert_eq!(worktrees.begin(first).await.unwrap(), Gate::Build);
            assert_eq!(worktrees.build(first).await.unwrap(), Preparation::Ready);
            let held = row(&worktrees, first).await;
            worktrees
                .sessions
                .set_title_if_unset(first, "Implement ENG-337".into())
                .await
                .unwrap();

            let workspace = worktrees
                .sessions
                .get_chat_session(first)
                .await
                .unwrap()
                .workspace_id;
            let second = worktrees
                .sessions
                .create_chat_session(CreateChatSessionCommand {
                    workspace_id: workspace,
                    title: None,
                    mode: AgentMode::Agent,
                    model_config: Default::default(),
                    sandbox_mechanism: None,
                })
                .await
                .unwrap()
                .id;
            // The row the old first-eight-characters naming wrote for a session
            // made in the same minute.
            worktrees
                .sessions
                .set_worktree(
                    second,
                    Worktree {
                        branch: "robi/other".into(),
                        state: WorktreeState::Preparing,
                        setup_phase: Some(SetupPhase::Create),
                        ..held.clone()
                    },
                )
                .await
                .unwrap();

            assert_eq!(worktrees.build(second).await.unwrap(), Preparation::Waiting);
            let refused = row(&worktrees, second).await;
            assert_eq!(refused.state, WorktreeState::SetupFailed);
            assert_eq!(refused.setup_phase, Some(SetupPhase::Create));
            let message = refused.message.unwrap();
            assert!(
                message.contains("already the worktree of session \"Implement ENG-337\""),
                "{message}"
            );

            let tree = PathBuf::from(&held.path);
            let head = std::process::Command::new("git")
                .args(["branch", "--show-current"])
                .current_dir(&tree)
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&head.stdout).trim(), held.branch);
            assert!(!git::branch_exists(&root, "robi/other").await);
            assert_eq!(row(&worktrees, first).await.state, WorktreeState::Ready);
            let log = std::fs::read_to_string(paths::log_path(&tree)).unwrap_or_default();
            assert!(!log.contains("already the worktree"), "{log}");
        }

        async fn root_reason(root: &Path) -> String {
            std::fs::create_dir_all(root.join(".robi")).unwrap();
            write_table(root, "[worktrees]\n");
            let root = root.canonicalize().unwrap();
            let (worktrees, session) = harness(&root).await;
            assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Ready);
            let stored = row(&worktrees, session).await;
            assert_eq!(stored.state, WorktreeState::Root);
            // Recorded once: the next send does not try again.
            assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Ready);
            stored.message.unwrap()
        }

        #[tokio::test]
        async fn a_workspace_that_is_not_a_repository_says_why() {
            let root = std::env::temp_dir().join(format!(
                "robi-worktree-plain-{}",
                uuid::Uuid::now_v7().simple()
            ));
            let message = root_reason(&root).await;
            assert!(
                message.contains("this workspace is not a git repository"),
                "{message}"
            );
            let _ = std::fs::remove_dir_all(&root);
        }

        #[tokio::test]
        async fn a_subdirectory_of_a_repository_says_which_repository() {
            let root = repo("outer", "[worktrees]\n").join("inner");
            let _ = std::fs::remove_dir_all(&root);
            let message = root_reason(&root).await;
            assert!(
                message.contains("a subdirectory of the repository at"),
                "{message}"
            );
            assert!(
                message.ends_with("This session works in the workspace root"),
                "{message}"
            );
        }

        #[tokio::test]
        async fn a_bad_table_is_refused_with_the_files_name() {
            let root = repo("bad-table", "[worktrees]\nincldue = []\n");
            let (worktrees, session) = harness(&root).await;
            match worktrees.begin(session).await {
                Err(ServiceError::Conflict(message)) => {
                    assert!(message.starts_with(".robi/sandbox.toml: "), "{message}")
                }
                other => panic!("expected a conflict, got {other:?}"),
            }
        }

        #[tokio::test]
        async fn a_failed_create_cannot_be_continued_but_can_be_retried() {
            let root = repo("bad-base", "[worktrees]\nbase = \"no-such-ref\"\n");
            let (worktrees, session) = harness(&root).await;
            assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
            assert_eq!(
                worktrees.build(session).await.unwrap(),
                Preparation::Waiting
            );
            let failed = row(&worktrees, session).await;
            assert_eq!(failed.setup_phase, Some(SetupPhase::Create));
            assert!(failed.message.unwrap().contains("base = \"no-such-ref\""));
            assert!(matches!(
                worktrees.skip(session).await,
                Err(ServiceError::Conflict(_))
            ));

            write_table(&root, "[worktrees]\n");
            assert_eq!(worktrees.retry(session).await.unwrap(), Gate::Build);
            assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
        }

        #[tokio::test]
        async fn a_repository_with_no_table_still_makes_the_tree_it_asked_for() {
            let root = repo("no-table", "");
            let (worktrees, session) = harness(&root).await;
            worktrees.request(session, None).await.unwrap();
            let asked = row(&worktrees, session).await;
            assert_eq!(asked.state, WorktreeState::Preparing);
            assert_eq!(asked.base_ref, "HEAD");
            assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
            assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
            let ready = row(&worktrees, session).await;
            assert_eq!(ready.state, WorktreeState::Ready);
            assert!(Path::new(&ready.path).is_dir(), "{}", ready.path);
        }

        #[tokio::test]
        async fn a_session_that_asked_for_nothing_stays_in_the_root_with_no_table() {
            let root = repo("no-table-off", "");
            let (worktrees, session) = harness(&root).await;
            assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Ready);
            let stayed = row(&worktrees, session).await;
            assert_eq!(stayed.state, WorktreeState::Root);
            assert_eq!(stayed.message.as_deref(), Some(WORKTREE_ROOT));
        }

        #[tokio::test]
        async fn a_build_left_running_is_failed_at_startup() {
            let root = repo("sweep", "[worktrees]\n");
            let (worktrees, session) = harness(&root).await;
            assert_eq!(worktrees.begin(session).await.unwrap(), Gate::Build);
            worktrees.sweep_interrupted().await;
            let swept = row(&worktrees, session).await;
            assert_eq!(swept.state, WorktreeState::SetupFailed);
            assert_eq!(swept.message.as_deref(), Some(INTERRUPTED));
        }
    }
}
