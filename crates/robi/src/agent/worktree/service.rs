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
//! Nothing here runs until a workspace has a `[worktrees]` table, and nothing
//! here runs for a second turn: a session can only ever have one worktree, and
//! its root does not move after the branch is made.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use robi_core::ids::{SessionId, WorkspaceId};

use crate::agent::sandbox::project_files;
use crate::agent::sandbox::{NetworkMode, Profile, WriteAccess};
use crate::agent::worktree::setup::{Hooks, Log};
use crate::agent::worktree::{config, git, include, paths, setup};
use crate::domain::chat_session::model::{ChatSession, SetupPhase, Worktree, WorktreeState};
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
    /// Where the setup log is, once the tree has a path.
    pub log_path: Option<String>,
    pub uncommitted: usize,
    pub commits: usize,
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
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Removal {
    pub uncommitted: usize,
    pub commits: usize,
    /// The branch outlived the worktree because it has commits.
    pub kept_branch: bool,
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
    "robi stopped during worktree setup, and the message you sent was not kept. Retry, then send it again";

/// The worktree harness, shared by the runtime, the routes, and the delete.
pub struct Worktrees {
    pub sessions: Arc<ChatSessionService>,
    pub settings: Option<Arc<dyn SettingsStore>>,
    /// The user's home, for the setup environment and the toolchain reads.
    pub home: PathBuf,
}

impl Worktrees {
    /// Decide what a send does about the worktree, quickly.
    ///
    /// A table that does not parse and a full workspace are refused here, so the
    /// composer shows the error and keeps the draft. A new tree is recorded as
    /// `preparing` and left to [`Self::build`].
    pub async fn begin(&self, session: SessionId) -> Result<Gate, ServiceError> {
        let chat = self.sessions.get_chat_session(session).await?;
        match chat.worktree.as_ref().map(|worktree| worktree.state) {
            Some(WorktreeState::Ready) | Some(WorktreeState::Root) => Ok(Gate::Ready),
            Some(WorktreeState::Removed) => Err(ServiceError::Conflict(
                "this session's worktree was removed. Start a new session".into(),
            )),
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
                        let log = Log::for_worktree(Path::new(&worktree.path));
                        log.line(&format!("!! {} failed: {message}", phase.as_str()))
                            .await;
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
        match action {
            WorktreeAction::Approve => self.approve(session).await,
            WorktreeAction::Skip | WorktreeAction::ContinueWithoutSetup => self.skip(session).await,
            WorktreeAction::Retry => self.retry(session).await,
        }
    }

    /// Approve the setup digest, then build as a retry does.
    pub async fn approve(&self, session: SessionId) -> Result<Gate, ServiceError> {
        let (_, _, table) = self.context(session).await?;
        if let Some(table) = table {
            let digest = self.digest(&table).await?;
            self.store_grant(&digest).await?;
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
    /// directory on disk.
    pub async fn remove(
        &self,
        session: SessionId,
        worktree: &Worktree,
        workspace_root: &Path,
    ) -> Result<Removal, String> {
        let path = PathBuf::from(&worktree.path);
        let mut removal = Removal::default();
        if path.exists() {
            let counts = git::counts(&path, &worktree.base).await.unwrap_or_default();
            removal.uncommitted = counts.uncommitted;
            removal.commits = counts.commits;
            self.teardown(&path, workspace_root).await;
            git::remove(workspace_root, &path, true)
                .await
                .map_err(|err| format!("git worktree remove: {err}"))?;
        }
        let _ = std::fs::remove_file(paths::marker_path(&path));
        let _ = std::fs::remove_file(paths::log_path(&path));
        if removal.commits > 0 {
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
        if !worktree.state.is_ready() {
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
                if let Err(err) = self.sessions.set_worktree_branch(session, branch).await {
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
            log_path: (!worktree.path.is_empty()).then(|| {
                paths::log_path(Path::new(&worktree.path))
                    .display()
                    .to_string()
            }),
            uncommitted: 0,
            commits: 0,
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
        if worktree.state.is_ready() {
            if let Ok(counts) = git::counts(Path::new(&worktree.path), &worktree.base).await {
                detail.uncommitted = counts.uncommitted;
                detail.commits = counts.commits;
            }
        }
        Ok(detail)
    }

    /// Whether the session's root is its worktree, for the delete path.
    pub fn has_worktree(chat: &ChatSession) -> Option<&Worktree> {
        chat.worktree
            .as_ref()
            .filter(|worktree| worktree.state.holds_a_worktree())
    }

    /// Record the tree a first send is about to make, or why it cannot have one.
    async fn start(&self, chat: ChatSession) -> Result<Gate, ServiceError> {
        let session = chat.id;
        let workspace = self.workspace(chat.workspace_id).await?;
        let root = canonical(&workspace.root);
        let Some(table) = self.load(&root).await? else {
            return Ok(Gate::Ready);
        };

        // A directory that cannot hold a worktree records that once, with the
        // reason, so no later turn retries and the user learns why.
        if let Some(reason) = refusal(&root).await {
            tracing::info!(%session, %reason, "workspace cannot hold worktrees; running in the root");
            self.sessions
                .set_worktree(
                    session,
                    Worktree::root(format!(
                        "Worktrees are on in .robi/sandbox.toml, but {reason}. This session works in the workspace root"
                    )),
                )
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
        let worktree = Worktree {
            path: paths::worktree_path(&root, session).display().to_string(),
            branch: format!("{prefix}{}", paths::short_id(session)),
            base: String::new(),
            base_ref: table.base.clone(),
            state: WorktreeState::Preparing,
            setup_phase: Some(SetupPhase::Create),
            message: None,
            phase_started_at: None,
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
        let table = match self.load(&root).await {
            Ok(Some(table)) => table,
            Ok(None) => {
                // The table was removed since the send. Nothing to set up.
                self.sessions
                    .set_worktree_state(session, WorktreeState::Ready, None, None)
                    .await?;
                return Ok(Preparation::Ready);
            }
            Err(err) => return Err(BuildError::Failed(SetupPhase::Create, err.user_message())),
        };
        let path = PathBuf::from(&worktree.path);
        if let Err(err) = git::exclude_worktrees(&root).await {
            tracing::warn!(%session, %err, "the worktree directory was not added to .git/info/exclude");
        }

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
            let log = Log::for_worktree(&path);
            log.section("create").await;
            self.progress(session, SetupPhase::Create, "git worktree add", 1, 1);
            let base = git::base_commit(&root, &table.base).await.map_err(|err| {
                BuildError::Failed(
                    SetupPhase::Create,
                    format!("base = \"{}\" in .robi/sandbox.toml: {err}", table.base),
                )
            })?;
            // A stale registration from a tree deleted by hand would refuse the
            // path, and a branch from an earlier attempt would refuse `-b`.
            let _ = git::prune(&root).await;
            let added = if git::branch_exists(&root, &worktree.branch).await {
                git::add_existing(&root, &path, &worktree.branch).await
            } else {
                git::add(&root, &path, &worktree.branch, &base).await
            };
            added.map_err(|err| {
                BuildError::Failed(SetupPhase::Create, format!("git worktree add: {err}"))
            })?;
            log.line(&format!(
                "worktree at {} on {} from {} ({base})",
                path.display(),
                worktree.branch,
                table.base
            ))
            .await;
            setup::write_marker(&path, &setup::Marker::default()).ok();
            worktree.base = base;
            worktree.base_ref = table.base.clone();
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

        // A tracked file on the floor is visible here and the harness says so
        // once, rather than hiding what the repository already committed.
        match git::tracked_floor_files(&path).await {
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
        self.run_setup(session, &worktree, &root, &table).await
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
        let env = setup::environment(&setup::Environment {
            home: &self.home,
            root: workspace_root,
            worktree: &path,
            branch: &worktree.branch,
            session,
            pass_env: &table.pass_env,
            path_entries: &path_entries,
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
            self.run_sandbox(session, workspace_root, &path, sandbox, env, &log)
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
    async fn run_sandbox(
        &self,
        session: SessionId,
        workspace_root: &Path,
        worktree: &Path,
        sandbox: &config::Sandbox,
        env: Vec<(String, String)>,
        log: &Log,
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
        let profile = Profile {
            sandboxed: true,
            write: WriteAccess::ReadWrite,
            workspace: worktree.to_path_buf(),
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
            deny_reads: Vec::new(),
            deny_writes: Vec::new(),
        };
        let mechanism =
            crate::agent::sandbox::container::config::mechanism(self.settings.as_deref()).await;
        let project_files_on = self
            .setting(keys::SANDBOX_PROJECT_FILES)
            .await
            .is_some_and(|value| value == keys::PROJECT_FILES_ON);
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
            .with_mechanism(mechanism)
            .with_registry(registry);
            let outcome = crate::agent::sandbox::launch(launch).await;
            log.command(command, &outcome).await;
            match &outcome {
                Ok(output) if output.exit_code == 0 && !output.killed => {}
                _ => {
                    result = Err(setup::failure_message(
                        command,
                        &outcome,
                        sandbox.timeout,
                        "[worktrees.sandbox]",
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
    fn progress(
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
    async fn load(&self, root: &Path) -> Result<Option<config::Resolved>, ServiceError> {
        let root = root.to_path_buf();
        crate::agent::blocking::call(move || config::load(&root))
            .await
            .map_err(|err| {
                tracing::warn!(%err, "blocking work failed");
                ServiceError::Unknown
            })?
            .map_err(|err| ServiceError::Conflict(format!(".robi/sandbox.toml: {err}")))
    }

    async fn teardown(&self, worktree: &Path, workspace_root: &Path) {
        if self.setting(keys::WORKTREE_HOST_SETUP).await == Some("off".to_owned()) {
            return;
        }
        let marker = setup::read_marker(worktree);
        if !marker.host_setup_ran {
            return;
        }
        let root = workspace_root.to_path_buf();
        let table = match crate::agent::blocking::call(move || config::load(&root)).await {
            Ok(Ok(Some(table))) => table,
            _ => return,
        };
        let Some(host) = &table.host else {
            return;
        };
        let Some(teardown) = &host.teardown else {
            return;
        };
        // A teardown edited since the approval is not run: the digest the user
        // agreed to is not this one.
        let Ok(digest) = self.digest(&table).await else {
            return;
        };
        if !self.approved(&digest).await {
            tracing::warn!("teardown skipped: the setup changed since it was approved");
            return;
        }
        let branch = worktree
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let path_entries = self.setting(keys::PATH_ENTRIES).await.unwrap_or_default();
        let env = setup::environment(&setup::Environment {
            home: &self.home,
            root: workspace_root,
            worktree,
            branch: &branch,
            session: SessionId::new(),
            pass_env: &table.pass_env,
            path_entries: &path_entries,
        });
        if let Err(err) = setup::run(
            worktree,
            &teardown.commands(),
            env,
            host.timeout,
            &Hooks::quiet("[worktrees.host]"),
        )
        .await
        {
            tracing::warn!(%err, "teardown failed");
        }
    }

    async fn check_cap(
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
            .filter(|chat| chat.id != session)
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
        let name = oldest
            .map(|id| id.to_string())
            .unwrap_or_else(|| "an older session".to_owned());
        Err(ServiceError::Conflict(format!(
            "this workspace already has {max} worktrees. Delete the worktree of the least recently used session ({name}) and try again"
        )))
    }

    async fn context(
        &self,
        session: SessionId,
    ) -> Result<(ChatSession, PathBuf, Option<config::Resolved>), ServiceError> {
        let chat = self.sessions.get_chat_session(session).await?;
        let workspace = self.workspace(chat.workspace_id).await?;
        let root = canonical(&workspace.root);
        let table = self.load(&root).await?;
        Ok((chat, root, table))
    }

    async fn workspace(&self, id: WorkspaceId) -> Result<Workspace, ServiceError> {
        self.sessions
            .workspaces
            .get_workspace(id)
            .await?
            .ok_or_else(|| ServiceError::NotFound(id.to_string()))
    }

    async fn digest(&self, table: &config::Resolved) -> Result<String, ServiceError> {
        let table = table.clone();
        crate::agent::blocking::call(move || table.digest())
            .await
            .map_err(|err| {
                tracing::warn!(%err, "blocking work failed");
                ServiceError::Unknown
            })?
            .map_err(|err| ServiceError::BadRequest(err.to_string()))
    }

    async fn approved(&self, digest: &str) -> bool {
        match self.setting(keys::WORKTREE_SETUP_GRANTS).await {
            Some(stored) => project_files::granted(&stored, digest),
            None => false,
        }
    }

    async fn store_grant(&self, digest: &str) -> Result<(), ServiceError> {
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

    async fn setting(&self, key: &str) -> Option<String> {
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

fn canonical(root: &str) -> PathBuf {
    let root = PathBuf::from(root);
    root.canonicalize().unwrap_or(root)
}

/// Run blocking filesystem work off the async workers, flattening both errors.
async fn blocking<T, F>(work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    crate::agent::blocking::call(work).await?
}

/// Why a workspace cannot hold worktrees, as the end of a sentence, or `None`.
async fn refusal(root: &Path) -> Option<String> {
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

/// The setup a session's table would run, for the approval card.
pub fn setup_summary(table: &config::Resolved) -> (bool, bool, bool) {
    (
        table.host.is_some(),
        table.sandbox.is_some(),
        !table.include.is_empty(),
    )
}

#[cfg(test)]
mod tests {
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
            }),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
            last_used_at: chrono::Utc::now(),
        };
        assert!(Worktrees::has_worktree(&chat).is_none());
        chat.worktree.as_mut().unwrap().state = WorktreeState::Ready;
        assert!(Worktrees::has_worktree(&chat).is_some());
    }

    mod build {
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

        fn git(cwd: &Path, args: &[&str]) {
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
        fn repo(name: &str, table: &str) -> PathBuf {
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

        fn write_table(root: &Path, table: &str) {
            std::fs::write(root.join(".robi/sandbox.toml"), table).unwrap();
        }

        async fn harness(root: &Path) -> (Worktrees, SessionId) {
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
                })
                .await
                .unwrap();
            let worktrees = Worktrees {
                sessions,
                settings: Some(Arc::new(MemorySettingsStore::new())),
                home: std::env::temp_dir(),
            };
            (worktrees, chat.id)
        }

        async fn row(worktrees: &Worktrees, session: SessionId) -> Worktree {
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
