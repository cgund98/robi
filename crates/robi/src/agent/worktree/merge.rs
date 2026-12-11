//! Landing a session's branch on a target branch.
//!
//! The flow is in docs/src/design/workspace/worktrees.md. In short: the target
//! tip is merged (or rebased onto) inside the session's own tree first, where a
//! conflict stops with markers that the agent or the user resolves. Then the
//! target moves: by `git merge` in the main checkout when the target is checked
//! out there, or by `commit-tree` and `update-ref` when it is not checked out
//! anywhere, so no working tree is touched. The host is never left mid-merge.
//!
//! The agent cannot write to the tree's git directory, which lives under the
//! main checkout's `.git`. robi stages, commits, and continues on its behalf;
//! the agent only edits files.
//!
//! What the user chose is stored on the row as a [`MergeRequest`]. Whether git
//! is mid-merge is read from the tree every time, so a merge the user finished
//! or aborted by hand is seen as it is.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use robi_core::ids::{SessionId, WorkspaceId};

use crate::agent::worktree::service::{blocking, canonical, Worktrees};
use crate::agent::worktree::setup::{self, Log};
use crate::agent::worktree::{git, paths};
use crate::domain::chat_session::cleanup::CleanupProgress;
use crate::domain::chat_session::lease::{Resource, Scope};
use crate::domain::chat_session::model::{
    ChatSession, MergeRequest, MergeStrategy, Worktree, WorktreeState,
};
use crate::domain::error::ServiceError;
use crate::domain::settings::keys;

/// Where a new target branch starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartPoint {
    /// The branch the main checkout has checked out.
    #[default]
    Host,
    /// The commit this session's branch started from.
    Base,
}

impl StartPoint {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "host" => Ok(Self::Host),
            "base" => Ok(Self::Base),
            _ => Err(format!("unknown start point: {value}. Use host or base")),
        }
    }
}

/// What the dialog asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOptions {
    /// `None` means the branch the main checkout has checked out.
    pub target: Option<String>,
    pub from: StartPoint,
    pub strategy: MergeStrategy,
    pub message: Option<String>,
    pub remove: bool,
}

/// How the target relates to the checkouts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetStatus {
    /// Checked out in the main checkout. Landing runs `git merge` there.
    Host,
    /// Exists and is checked out nowhere. Landing moves the ref.
    Existing,
    /// Does not exist; landing creates it from the start point.
    New,
    /// Cannot be merged into, and why.
    Refused(String),
}

impl TargetStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Existing => "existing",
            Self::New => "new",
            Self::Refused(_) => "refused",
        }
    }
}

/// One local branch for the target picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchOption {
    pub name: String,
    pub checked_out_at: Option<String>,
    pub is_host: bool,
}

/// Where a merge stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeStatus {
    /// No merge is running.
    Idle,
    /// Git stopped on conflicts in the tree.
    Conflicted {
        files: Vec<String>,
        rebase: Option<(usize, usize)>,
    },
    /// `[worktrees.merge] check` failed before landing.
    CheckFailed { message: String },
    /// The main checkout refused the landing: uncommitted changes in files the
    /// merge changes, or an operation in progress there.
    HostBlocked { message: String, files: Vec<String> },
    /// The tree has the target merged in and waits to land.
    Integrated,
    /// A sync with the base finished: the branch now sits on `onto`.
    Synced {
        onto: String,
        commit: String,
        /// The branch already had the base's tip; nothing moved.
        already: bool,
    },
    /// The work landed.
    Merged {
        target: String,
        commit: String,
        /// `git push -u <remote> <target>` when the target has no upstream.
        push: Option<String>,
        removed: bool,
    },
}

impl MergeStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Conflicted { .. } => "conflicted",
            Self::CheckFailed { .. } => "check_failed",
            Self::HostBlocked { .. } => "host_blocked",
            Self::Integrated => "integrated",
            Self::Synced { .. } => "synced",
            Self::Merged { .. } => "merged",
        }
    }
}

/// Everything the merge dialog shows before **Merge**.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergePreview {
    /// Why merging cannot run on this machine at all, such as an old git.
    pub unavailable: Option<String>,
    pub session_branch: String,
    pub host_branch: Option<String>,
    /// The resolved target. Empty when the host is detached and none was named.
    pub target: String,
    pub target_status: TargetStatus,
    pub checked_out_at: Option<String>,
    /// For a new target: where it would start, as text.
    pub from_label: Option<String>,
    pub base_label: String,
    pub branches: Vec<BranchOption>,
    pub conflicts: Vec<String>,
    /// Files the merge would change on the target.
    pub files: usize,
    /// Commits the session branch has that the target does not.
    pub commits: usize,
    /// Uncommitted paths in the session's tree.
    pub tree_dirty: Vec<String>,
    /// Uncommitted paths in the main checkout that the merge would touch.
    pub host_dirty: Vec<String>,
    pub strategy: MergeStrategy,
    pub message: String,
    pub has_check: bool,
    pub status: MergeStatus,
}

/// What the agent is asked to do for a merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Resolve conflict markers.
    Resolve,
    /// Fix what `[worktrees.merge] check` reported.
    Fix,
}

impl Ask {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "resolve" => Ok(Self::Resolve),
            "fix" => Ok(Self::Fix),
            _ => Err(format!("unknown request: {value}. Use resolve or fix")),
        }
    }
}

/// Which side of a conflict to keep for one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Session,
    Target,
}

impl Side {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "session" => Ok(Self::Session),
            "target" => Ok(Self::Target),
            _ => Err(format!("unknown side: {value}. Use session or target")),
        }
    }
}

/// The parts of a session a merge step needs.
pub(super) struct Context {
    pub(super) chat: ChatSession,
    pub(super) worktree: Worktree,
    pub(super) root: PathBuf,
    pub(super) tree: PathBuf,
}

const MERGE_BUSY: &str =
    "another merge is landing in this workspace. Try again when it has finished";

impl Worktrees {
    /// Check the machine's git once: merging needs `merge-tree --write-tree`.
    async fn git_supports_merge(&self, root: &Path) -> Result<(), String> {
        let ((major, minor), text) = git::version(root).await?;
        if (major, minor) < git::MERGE_MIN_VERSION {
            return Err(format!(
                "merging needs git {}.{} or later; this machine has {text}",
                git::MERGE_MIN_VERSION.0,
                git::MERGE_MIN_VERSION.1
            ));
        }
        Ok(())
    }

    pub(super) async fn merge_context(&self, session: SessionId) -> Result<Context, ServiceError> {
        let chat = self.sessions.get_chat_session(session).await?;
        let workspace = self.workspace(chat.workspace_id).await?;
        let root = canonical(&workspace.root);
        let worktree = chat
            .worktree
            .clone()
            .filter(|worktree| worktree.state.holds_a_worktree() && !worktree.path.is_empty())
            .ok_or_else(|| {
                ServiceError::Conflict("this session has no worktree to merge".into())
            })?;
        if worktree.state != WorktreeState::Ready {
            return Err(ServiceError::Conflict(
                "the worktree is not ready. Finish its setup first".into(),
            ));
        }
        let tree = PathBuf::from(&worktree.path);
        if !tree.is_dir() {
            return Err(ServiceError::Conflict(
                "the worktree is not on disk. Send a message to make it again, then merge".into(),
            ));
        }
        Ok(Context {
            chat,
            worktree,
            root,
            tree,
        })
    }

    /// `worktree_merge_strategy`, or rebase when it is unset or unreadable.
    pub(crate) async fn default_strategy(&self) -> MergeStrategy {
        self.setting(keys::WORKTREE_MERGE_STRATEGY)
            .await
            .and_then(|value| MergeStrategy::parse(value.trim()).ok())
            .unwrap_or_default()
    }

    /// What merging into `target` would do. Touches no working tree.
    pub async fn merge_preview(
        &self,
        session: SessionId,
        target: Option<&str>,
        from: StartPoint,
    ) -> Result<MergePreview, ServiceError> {
        let ctx = self.merge_context(session).await?;
        let unavailable = self.git_supports_merge(&ctx.root).await.err();
        let host_branch = git::host_branch(&ctx.root).await;
        let branches = git::local_branches(&ctx.root)
            .await
            .map_err(ServiceError::Conflict)?;
        let stored = ctx.worktree.merge.clone();
        let target = match (stored.as_ref(), target) {
            (Some(merge), _) => merge.target.clone(),
            (None, Some(name)) if !name.trim().is_empty() => name.trim().to_owned(),
            _ => host_branch.clone().unwrap_or_default(),
        };
        let (target_status, checked_out_at) = self.target_status(&ctx, &target, &branches).await;
        let base_label = if ctx.worktree.base_ref.is_empty() {
            short(&ctx.worktree.base)
        } else {
            format!("{} at {}", ctx.worktree.base_ref, short(&ctx.worktree.base))
        };
        let from_label = matches!(target_status, TargetStatus::New).then(|| match from {
            StartPoint::Host => host_branch
                .clone()
                .unwrap_or_else(|| "the main checkout's HEAD".to_owned()),
            StartPoint::Base => base_label.clone(),
        });

        let tree_dirty = git::dirty_files(&ctx.tree).await.unwrap_or_default();
        let mut conflicts = Vec::new();
        let mut files = 0;
        let mut commits = 0;
        let mut host_dirty = Vec::new();
        if unavailable.is_none() && !matches!(target_status, TargetStatus::Refused(_)) {
            let tip = match &target_status {
                TargetStatus::New => self.start_commit(&ctx, from).await,
                _ => git::rev_parse(&ctx.root, &format!("refs/heads/{target}")).await,
            };
            if let Some(tip) = tip {
                if let Ok(tree) = git::merge_tree(&ctx.root, &tip, &ctx.worktree.branch).await {
                    conflicts = tree.conflicts;
                }
                files = git::changed_files(&ctx.root, &tip, &ctx.worktree.branch)
                    .await
                    .map(|list| list.len())
                    .unwrap_or(0);
                commits = git::behind(&ctx.root, &tip, &ctx.worktree.branch)
                    .await
                    .unwrap_or(0);
                if matches!(target_status, TargetStatus::Host) {
                    host_dirty = self
                        .host_overlap(&ctx.root, &tip, &ctx.worktree.branch)
                        .await;
                }
            }
        }
        let status = self.merge_status_of(&ctx).await;
        let message = stored
            .as_ref()
            .map(|merge| merge.message.clone())
            .unwrap_or_else(|| default_message(&ctx.chat, &ctx.worktree.branch));
        let has_check =
            matches!(self.load(&ctx.root).await, Ok(Some(table)) if table.merge.is_some());
        Ok(MergePreview {
            unavailable,
            session_branch: ctx.worktree.branch.clone(),
            host_branch: host_branch.clone(),
            target,
            target_status,
            checked_out_at: checked_out_at.map(|path| path.display().to_string()),
            from_label,
            base_label,
            branches: branches
                .into_iter()
                .filter(|branch| branch.name != ctx.worktree.branch)
                .map(|branch| BranchOption {
                    is_host: host_branch.as_deref() == Some(branch.name.as_str()),
                    checked_out_at: branch.checked_out.map(|path| path.display().to_string()),
                    name: branch.name,
                })
                .collect(),
            conflicts,
            files,
            commits,
            tree_dirty,
            host_dirty,
            strategy: stored
                .as_ref()
                .map(|merge| merge.strategy)
                .unwrap_or(self.default_strategy().await),
            message,
            has_check,
            status,
        })
    }

    /// Where a merge running in this session stands, read from git.
    pub async fn merge_status(&self, session: SessionId) -> Result<MergeStatus, ServiceError> {
        let ctx = self.merge_context(session).await?;
        Ok(self.merge_status_of(&ctx).await)
    }

    async fn merge_status_of(&self, ctx: &Context) -> MergeStatus {
        let Some(merge) = &ctx.worktree.merge else {
            return MergeStatus::Idle;
        };
        if let Some(what) = git::in_progress(&ctx.tree).await {
            let files = git::conflicted_files(&ctx.tree).await.unwrap_or_default();
            return MergeStatus::Conflicted {
                files,
                rebase: match what {
                    git::InProgress::Rebase { step, total } => Some((step, total)),
                    _ => None,
                },
            };
        }
        if let Some(message) = &merge.check_failed {
            return MergeStatus::CheckFailed {
                message: message.clone(),
            };
        }
        MergeStatus::Integrated
    }

    /// The target's relation to the checkouts, or why it is refused.
    async fn target_status(
        &self,
        ctx: &Context,
        target: &str,
        branches: &[git::LocalBranch],
    ) -> (TargetStatus, Option<PathBuf>) {
        if target.is_empty() {
            return (
                TargetStatus::Refused(
                    "the main checkout has no branch checked out. Name a branch to merge into"
                        .into(),
                ),
                None,
            );
        }
        if target == ctx.worktree.branch {
            return (
                TargetStatus::Refused("that is this session's own branch".into()),
                None,
            );
        }
        if let Err(reason) = git::check_branch_name(&ctx.root, target).await {
            return (TargetStatus::Refused(reason), None);
        }
        match branches.iter().find(|branch| branch.name == target) {
            None => (TargetStatus::New, None),
            Some(branch) => match &branch.checked_out {
                None => (TargetStatus::Existing, None),
                Some(path) if same_path(path, &ctx.root) => (TargetStatus::Host, Some(path.clone())),
                Some(path) => (
                    TargetStatus::Refused(format!(
                        "{target} is checked out at {}. Switch that checkout to another branch first",
                        path.display()
                    )),
                    Some(path.clone()),
                ),
            },
        }
    }

    /// The commit a new target would start from.
    async fn start_commit(&self, ctx: &Context, from: StartPoint) -> Option<String> {
        match from {
            StartPoint::Host => git::rev_parse(&ctx.root, "HEAD").await,
            StartPoint::Base => git::rev_parse(&ctx.root, &ctx.worktree.base).await,
        }
    }

    /// Uncommitted paths in the main checkout that landing would overwrite.
    async fn host_overlap(&self, root: &Path, target_tip: &str, branch: &str) -> Vec<String> {
        let dirty: HashSet<String> = git::dirty_files(root)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        if dirty.is_empty() {
            return Vec::new();
        }
        let mut overlap: Vec<String> = git::changed_files(root, target_tip, branch)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|path| dirty.contains(path))
            .collect();
        overlap.sort();
        overlap
    }

    /// Start a merge: store the choice, merge the target into the tree, run the
    /// check, and land when nothing stops it.
    pub async fn merge_start(
        &self,
        session: SessionId,
        options: MergeOptions,
    ) -> Result<MergeStatus, ServiceError> {
        let ctx = self.merge_context(session).await?;
        self.git_supports_merge(&ctx.root)
            .await
            .map_err(ServiceError::Conflict)?;
        if ctx.worktree.merge.is_some() {
            return Err(ServiceError::Conflict(
                "a merge is already running in this session. Continue or abort it".into(),
            ));
        }
        if git::in_progress(&ctx.tree).await.is_some() {
            return Err(ServiceError::Conflict(
                "git is in the middle of a merge or rebase in this worktree. Finish or abort it first".into(),
            ));
        }
        let dirty = git::dirty_files(&ctx.tree).await.unwrap_or_default();
        if !dirty.is_empty() {
            return Err(ServiceError::Conflict(format!(
                "the worktree has {} uncommitted {}. Commit them first",
                dirty.len(),
                if dirty.len() == 1 { "file" } else { "files" }
            )));
        }
        let host_branch = git::host_branch(&ctx.root).await;
        let target = options
            .target
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .or(host_branch.clone())
            .unwrap_or_default();
        let branches = git::local_branches(&ctx.root)
            .await
            .map_err(ServiceError::Conflict)?;
        let (status, _) = self.target_status(&ctx, &target, &branches).await;
        let (from, from_label) = match status {
            TargetStatus::Refused(reason) => return Err(ServiceError::Conflict(reason)),
            TargetStatus::New => {
                let commit = self.start_commit(&ctx, options.from).await.ok_or_else(|| {
                    ServiceError::Conflict(
                        "the start point for the new branch is not a commit".into(),
                    )
                })?;
                let label = match options.from {
                    StartPoint::Host => host_branch.clone().unwrap_or_else(|| short(&commit)),
                    StartPoint::Base => {
                        if ctx.worktree.base_ref.is_empty() {
                            short(&commit)
                        } else {
                            ctx.worktree.base_ref.clone()
                        }
                    }
                };
                (Some(commit), Some(label))
            }
            TargetStatus::Host | TargetStatus::Existing => {
                let tip = git::rev_parse(&ctx.root, &format!("refs/heads/{target}"))
                    .await
                    .unwrap_or_default();
                if git::is_ancestor(&ctx.root, &ctx.worktree.branch, &tip).await {
                    return Err(ServiceError::Conflict(format!(
                        "{target} already has everything on {}. Nothing to merge",
                        ctx.worktree.branch
                    )));
                }
                (None, None)
            }
        };
        let message = options
            .message
            .map(|message| message.trim().to_owned())
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| default_message(&ctx.chat, &ctx.worktree.branch));
        let request = MergeRequest {
            target,
            from,
            from_label,
            strategy: options.strategy,
            message,
            remove: options.remove,
            integrated: None,
            check_failed: None,
            sync_ref: None,
            sync_from: None,
        };
        self.sessions
            .set_worktree_merge(session, Some(request))
            .await?;
        tracing::info!(%session, "merge started");
        match self.advance(session, false).await {
            Ok(status) => Ok(status),
            // A stop the user acts on comes back as `Ok`. An error here means
            // the merge could not go on, so it is undone rather than left
            // stored, where it would refuse the retry as already running.
            Err(err) => {
                tracing::info!(%session, %err, "merge failed to start; undoing it");
                if let Some(what) = git::in_progress(&ctx.tree).await {
                    if let Err(abort) = git::abort(&ctx.tree, what).await {
                        tracing::warn!(%session, %abort, "the failed merge was not aborted");
                    }
                }
                self.sessions.set_worktree_merge(session, None).await?;
                Err(err)
            }
        }
    }

    /// Carry on after a conflict was resolved, a check was fixed, or the main
    /// checkout was cleaned. `land_anyway` skips a failed check.
    pub async fn merge_continue(
        &self,
        session: SessionId,
        land_anyway: bool,
    ) -> Result<MergeStatus, ServiceError> {
        let ctx = self.merge_context(session).await?;
        if ctx.worktree.merge.is_none() {
            return Err(ServiceError::Conflict(
                "no merge is running in this session".into(),
            ));
        }
        if let Some(what) = git::in_progress(&ctx.tree).await {
            if !self.conclude_resolved(&ctx, what).await? {
                return Ok(self
                    .merge_status_of(&self.merge_context(session).await?)
                    .await);
            }
        }
        self.advance(session, land_anyway).await
    }

    /// Stage resolved files and finish git's step. `false` when markers remain
    /// or git stopped again.
    async fn conclude_resolved(
        &self,
        ctx: &Context,
        mut what: git::InProgress,
    ) -> Result<bool, ServiceError> {
        // A rebase may stop on several commits in a row; each is concluded the
        // same way while its files are free of markers.
        loop {
            let files = git::conflicted_files(&ctx.tree).await.unwrap_or_default();
            let marked = with_markers(&ctx.tree, &files).await;
            if !marked.is_empty() {
                return Ok(false);
            }
            // Everything in the tree, not only the conflicted files: a merge or
            // sync starts from a clean tree, so every change since is part of
            // the resolution, such as a caller the agent fixed, a formatter
            // run, or a new test. Git refuses to go on while any of it is
            // unstaged. `-A` also stages a conflicted file that was deleted.
            git::run(&ctx.tree, &["add", "-A"])
                .await
                .map_err(|err| ServiceError::Conflict(format!("git add: {err}")))?;
            if let Err(err) = git::conclude(&ctx.tree, what).await {
                if git::conflicted_files(&ctx.tree)
                    .await
                    .unwrap_or_default()
                    .is_empty()
                    && git::in_progress(&ctx.tree).await.is_some()
                {
                    return Err(ServiceError::Conflict(format!(
                        "git could not continue: {err}"
                    )));
                }
            }
            match git::in_progress(&ctx.tree).await {
                None => return Ok(true),
                Some(next) => {
                    if !git::conflicted_files(&ctx.tree)
                        .await
                        .unwrap_or_default()
                        .is_empty()
                    {
                        return Ok(false);
                    }
                    what = next;
                }
            }
        }
    }

    /// Abort the merge: undo git's step in the tree and forget the choice.
    pub async fn merge_abort(&self, session: SessionId) -> Result<MergeStatus, ServiceError> {
        let ctx = self.merge_context(session).await?;
        if let Some(what) = git::in_progress(&ctx.tree).await {
            git::abort(&ctx.tree, what)
                .await
                .map_err(|err| ServiceError::Conflict(format!("git could not abort: {err}")))?;
        }
        self.sessions.set_worktree_merge(session, None).await?;
        tracing::info!(%session, "merge aborted");
        Ok(MergeStatus::Idle)
    }

    /// Resolve one conflicting file by keeping one side whole.
    pub async fn merge_take_side(
        &self,
        session: SessionId,
        path: &str,
        side: Side,
    ) -> Result<MergeStatus, ServiceError> {
        let ctx = self.merge_context(session).await?;
        let Some(what) = git::in_progress(&ctx.tree).await else {
            return Err(ServiceError::Conflict(
                "there is no conflict to resolve".into(),
            ));
        };
        let files = git::conflicted_files(&ctx.tree).await.unwrap_or_default();
        if !files.iter().any(|file| file == path) {
            return Err(ServiceError::BadRequest(format!(
                "{path} is not in conflict"
            )));
        }
        git::take_side(
            &ctx.tree,
            path,
            side == Side::Session,
            matches!(what, git::InProgress::Rebase { .. }),
        )
        .await
        .map_err(|err| ServiceError::Conflict(format!("git checkout: {err}")))?;
        Ok(self
            .merge_status_of(&self.merge_context(session).await?)
            .await)
    }

    /// The instruction the agent gets for a merge step it can do.
    pub async fn merge_instruction(
        &self,
        session: SessionId,
        ask: Ask,
    ) -> Result<String, ServiceError> {
        let ctx = self.merge_context(session).await?;
        let merge =
            ctx.worktree.merge.clone().ok_or_else(|| {
                ServiceError::Conflict("no merge is running in this session".into())
            })?;
        match ask {
            Ask::Resolve => {
                let files = git::conflicted_files(&ctx.tree).await.unwrap_or_default();
                if files.is_empty() {
                    return Err(ServiceError::Conflict(
                        "there is no conflict to resolve".into(),
                    ));
                }
                let how = if merge.strategy == MergeStrategy::Rebase {
                    format!(
                        "Rebasing this session's branch `{}` onto `{}`",
                        ctx.worktree.branch, merge.target
                    )
                } else {
                    format!(
                        "Merging `{}` into this session's branch `{}`",
                        merge.target, ctx.worktree.branch
                    )
                };
                Ok(format!(
                    "{how} stopped on conflicts in:\n\n{}\n\nResolve every conflict marker (`<<<<<<<`, `=======`, `>>>>>>>`) in those files, keeping the intent of both sides, then run the project's checks. Do not run `git add`, `git commit`, or `git merge --abort`: robi stages every change in the worktree, including any other files you edit, and finishes the merge when you are done.",
                    files
                        .iter()
                        .map(|file| format!("- {file}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ))
            }
            Ask::Fix => {
                let failure = merge.check_failed.clone().ok_or_else(|| {
                    ServiceError::Conflict("the merge check has not failed".into())
                })?;
                Ok(format!(
                    "The merge check in `[worktrees.merge]` failed before landing this session's work on `{}`:\n\n```\n{failure}\n```\n\nFix the cause in this worktree. Do not run `git commit`: robi commits your fix and runs the check again when you are done.",
                    merge.target
                ))
            }
        }
    }

    /// Move the merge as far as it goes: integrate, check, land.
    async fn advance(
        &self,
        session: SessionId,
        land_anyway: bool,
    ) -> Result<MergeStatus, ServiceError> {
        let mut ctx = self.merge_context(session).await?;
        // The lease stops another process; it is shared within this one, so
        // the in-process claim stops a second merge started here.
        let Some(_claim) = MergeClaim::take(ctx.chat.workspace_id) else {
            return Err(ServiceError::Conflict(MERGE_BUSY.into()));
        };
        let Ok(_merge_lease) = self.sessions.locks.try_acquire(
            &Resource::WorkspaceMerge(ctx.chat.workspace_id),
            Scope::Turn,
        ) else {
            return Err(ServiceError::Conflict(MERGE_BUSY.into()));
        };
        // A target that moves while this runs is merged in again; three rounds
        // is plenty for a person's pace and stops a loop against a busy branch.
        for _ in 0..3 {
            let mut merge = ctx.worktree.merge.clone().expect("a merge is stored");

            // A fix the agent made after a failed check is committed here.
            if merge.check_failed.is_some() && !land_anyway {
                let dirty = git::dirty_files(&ctx.tree).await.unwrap_or_default();
                if !dirty.is_empty() {
                    git::commit_all(
                        &ctx.tree,
                        &format!("Fix the merge check for {}", merge.target),
                    )
                    .await
                    .map_err(|err| ServiceError::Conflict(format!("git commit: {err}")))?;
                }
            }

            // Integrate the current target tip into the tree. A sync reads the
            // remote-tracking ref it fetched.
            let target_ref = merge
                .sync_ref
                .clone()
                .unwrap_or_else(|| format!("refs/heads/{}", merge.target));
            let current = git::rev_parse(&ctx.root, &target_ref).await;
            let tip = match (&current, &merge.from) {
                (Some(tip), _) => tip.clone(),
                (None, Some(from)) => from.clone(),
                (None, None) => {
                    self.sessions.set_worktree_merge(session, None).await?;
                    return Err(ServiceError::Conflict(format!(
                        "branch {} no longer exists. Start the merge again",
                        merge.target
                    )));
                }
            };
            let head = git::rev_parse(&ctx.tree, "HEAD").await.unwrap_or_default();
            if !git::is_ancestor(&ctx.tree, &tip, &head).await {
                let conflicts = match merge.strategy {
                    MergeStrategy::Rebase => {
                        git::rebase_onto(&ctx.tree, &tip, merge.sync_from.as_deref()).await
                    }
                    MergeStrategy::Merge | MergeStrategy::Squash => {
                        git::merge_into(
                            &ctx.tree,
                            &tip,
                            &format!("Merge {} into {}", merge.target, ctx.worktree.branch),
                        )
                        .await
                    }
                }
                .map_err(|err| ServiceError::Conflict(format!("git could not merge: {err}")))?;
                merge.integrated = Some(tip.clone());
                merge.check_failed = None;
                self.sessions
                    .set_worktree_merge(session, Some(merge.clone()))
                    .await?;
                if !conflicts.is_empty() {
                    tracing::info!(%session, files = conflicts.len(), "merge stopped on conflicts");
                    return Ok(self
                        .merge_status_of(&self.merge_context(session).await?)
                        .await);
                }
            } else if merge.integrated.as_deref() != Some(tip.as_str()) {
                merge.integrated = Some(tip.clone());
                self.sessions
                    .set_worktree_merge(session, Some(merge.clone()))
                    .await?;
            }

            // A sync ends here: the branch is on the base's tip, and nothing
            // lands anywhere.
            if merge.is_sync() {
                return self.finish_sync(&ctx, &merge, &tip).await;
            }

            // The check, unless the user chose to land anyway.
            if !land_anyway {
                if let Some(message) = self.run_check(&ctx).await? {
                    merge.check_failed = Some(message.clone());
                    self.sessions
                        .set_worktree_merge(session, Some(merge))
                        .await?;
                    return Ok(MergeStatus::CheckFailed { message });
                }
                if merge.check_failed.take().is_some() {
                    self.sessions
                        .set_worktree_merge(session, Some(merge.clone()))
                        .await?;
                }
            }

            match self.land(&ctx, &merge, current.as_deref(), &tip).await? {
                Landing::Landed(commit) => return self.finish(&ctx, &merge, &commit).await,
                Landing::Moved => {
                    ctx = self.merge_context(session).await?;
                    continue;
                }
                Landing::Blocked { message, files } => {
                    return Ok(MergeStatus::HostBlocked { message, files })
                }
            }
        }
        Err(ServiceError::Conflict(format!(
            "the target branch kept moving while the merge ran. Try again; {}",
            "the tree already has its latest commits merged in"
        )))
    }

    /// **Sync with base**: fetch the base and rebase the session's branch onto
    /// its tip, in the session's tree. A conflict stops like a merge does, with
    /// the same continue, abort, keep-a-side, and ask-the-agent steps.
    pub async fn sync_start(&self, session: SessionId) -> Result<MergeStatus, ServiceError> {
        self.sync_onto(session, None).await
    }

    /// **Change base**: make `base` (a local or remote branch, such as `main`
    /// or `origin/main`) the tree's base and rebase onto it. Only the commits
    /// after the recorded base move, so when the old base was merged and
    /// deleted its commits are not replayed. `None` syncs with the current base.
    pub async fn sync_onto(
        &self,
        session: SessionId,
        base: Option<String>,
    ) -> Result<MergeStatus, ServiceError> {
        let base = match base.as_deref().map(str::trim) {
            Some("") => return Err(ServiceError::BadRequest("the base branch is empty".into())),
            Some(base) => Some(base.to_owned()),
            None => None,
        };
        let ctx = self.merge_context(session).await?;
        if ctx.worktree.merge.is_some() {
            return Err(ServiceError::Conflict(
                "a merge or sync is already running in this session. Continue or abort it".into(),
            ));
        }
        if git::in_progress(&ctx.tree).await.is_some() {
            return Err(ServiceError::Conflict(
                "git is in the middle of a merge or rebase in this worktree. Finish or abort it first".into(),
            ));
        }
        let dirty = git::dirty_files(&ctx.tree).await.unwrap_or_default();
        if !dirty.is_empty() {
            return Err(ServiceError::Conflict(format!(
                "the worktree has {} uncommitted {}. Commit them first",
                dirty.len(),
                if dirty.len() == 1 { "file" } else { "files" }
            )));
        }
        if let Some(base) = &base {
            let remotes = git::remotes(&ctx.root).await;
            let local = git::rev_parse(&ctx.root, &format!("refs/heads/{base}")).await;
            let remote = base
                .split_once('/')
                .is_some_and(|(remote, _)| remotes.iter().any(|known| known == remote));
            if local.is_none() && !remote {
                return Err(ServiceError::Conflict(format!(
                    "{base} is not a branch in this repository"
                )));
            }
        }
        let base_ref = base.as_deref().unwrap_or(&ctx.worktree.base_ref);
        let (label, reference) = sync_target(&ctx.root, base_ref)
            .await
            .map_err(ServiceError::Conflict)?;
        let tip = git::rev_parse(&ctx.root, &reference).await.ok_or_else(|| {
            ServiceError::Conflict(format!("{label} is not a commit in this repository"))
        })?;
        let head = git::rev_parse(&ctx.tree, "HEAD").await.unwrap_or_default();
        // A new base: move only the commits after the old one.
        let old = ctx.worktree.base.trim();
        let sync_from =
            (base.is_some() && !old.is_empty() && git::is_ancestor(&ctx.tree, old, &head).await)
                .then(|| old.to_owned());
        if git::is_ancestor(&ctx.tree, &tip, &head).await {
            // Nothing to move, but the recorded base catches up, so a squash
            // and the counts measure from here.
            self.record_base(&ctx, &label, &tip, None).await?;
            return Ok(MergeStatus::Synced {
                onto: label,
                commit: head,
                already: true,
            });
        }
        let request = MergeRequest {
            target: label,
            from: None,
            from_label: None,
            strategy: MergeStrategy::Rebase,
            message: String::new(),
            remove: false,
            integrated: None,
            check_failed: None,
            sync_ref: Some(reference),
            sync_from,
        };
        self.sessions
            .set_worktree_merge(session, Some(request))
            .await?;
        tracing::info!(%session, "sync with base started");
        match self.advance(session, false).await {
            Ok(status) => Ok(status),
            Err(err) => {
                if let Some(what) = git::in_progress(&ctx.tree).await {
                    if let Err(abort) = git::abort(&ctx.tree, what).await {
                        tracing::warn!(%session, %abort, "the failed sync was not aborted");
                    }
                }
                self.sessions.set_worktree_merge(session, None).await?;
                Err(err)
            }
        }
    }

    /// After a sync: record the new base and forget the request.
    async fn finish_sync(
        &self,
        ctx: &Context,
        merge: &MergeRequest,
        tip: &str,
    ) -> Result<MergeStatus, ServiceError> {
        let head = git::rev_parse(&ctx.tree, "HEAD").await.unwrap_or_default();
        // The result is the answer, which the shell shows as a passing notice;
        // the row keeps no note of it.
        self.record_base(ctx, &merge.target, tip, None).await?;
        // The branch was rewritten; an older undo point no longer matches it.
        git::forget_undo(&ctx.tree, ctx.chat.id).await;
        tracing::info!(session = %ctx.chat.id, onto = %merge.target, "sync with base finished");
        Ok(MergeStatus::Synced {
            onto: merge.target.clone(),
            commit: head,
            already: false,
        })
    }

    /// Store `tip` as the tree's base, clear any stored request, and keep the
    /// row `ready`.
    async fn record_base(
        &self,
        ctx: &Context,
        label: &str,
        tip: &str,
        note: Option<String>,
    ) -> Result<(), ServiceError> {
        let mut worktree = self
            .sessions
            .get_chat_session(ctx.chat.id)
            .await?
            .worktree
            .unwrap_or_else(|| ctx.worktree.clone());
        worktree.base = tip.to_owned();
        worktree.base_ref = label.to_owned();
        worktree.merge = None;
        if note.is_some() {
            worktree.message = note;
        }
        self.sessions.set_worktree(ctx.chat.id, worktree).await?;
        Ok(())
    }

    /// Run `[worktrees.merge] check` in the sandbox. `Some(message)` on failure.
    async fn run_check(&self, ctx: &Context) -> Result<Option<String>, ServiceError> {
        let Some(table) = self.load(&ctx.root).await? else {
            return Ok(None);
        };
        let Some(check) = &table.merge else {
            return Ok(None);
        };
        let digest = self.digest(&table).await?;
        if !self.approved(&digest).await {
            return Ok(Some(
                "[worktrees.merge] check changed since the setup was approved, so it did not run. Approve the worktree setup again, or land anyway".into(),
            ));
        }
        let path_entries = self.setting(keys::PATH_ENTRIES).await.unwrap_or_default();
        let login_path = blocking(|| Ok(crate::agent::sandbox::login_path()))
            .await
            .unwrap_or_default();
        let env = setup::environment(&setup::Environment {
            home: &self.home,
            root: &ctx.root,
            worktree: &ctx.tree,
            branch: &ctx.worktree.branch,
            session: ctx.chat.id,
            pass_env: &table.pass_env,
            path_entries: &path_entries,
            login_path: &login_path,
        });
        let log = Log::for_worktree(&ctx.tree);
        log.section("merge check").await;
        Ok(self
            .run_sandbox(
                ctx.chat.id,
                &ctx.root,
                &ctx.tree,
                check,
                env,
                &log,
                "[worktrees.merge]",
            )
            .await
            .err())
    }

    /// Move the target to include the session's work.
    async fn land(
        &self,
        ctx: &Context,
        merge: &MergeRequest,
        current: Option<&str>,
        tip: &str,
    ) -> Result<Landing, ServiceError> {
        let head = git::rev_parse(&ctx.tree, "HEAD")
            .await
            .ok_or_else(|| ServiceError::Conflict("the worktree has no commit".into()))?;
        let branches = git::local_branches(&ctx.root)
            .await
            .map_err(ServiceError::Conflict)?;
        let checked_out = branches
            .iter()
            .find(|branch| branch.name == merge.target)
            .and_then(|branch| branch.checked_out.clone());
        match checked_out {
            Some(path) if same_path(&path, &ctx.root) => {
                if git::in_progress(&ctx.root).await.is_some() {
                    return Ok(Landing::Blocked {
                        message: "the main checkout is in the middle of a merge, rebase, or cherry-pick. Finish or abort it there, then continue".into(),
                        files: Vec::new(),
                    });
                }
                let files = self.host_overlap(&ctx.root, tip, &head).await;
                if !files.is_empty() {
                    return Ok(Landing::Blocked {
                        message: format!(
                            "the main checkout has uncommitted changes in files this merge changes. Commit or stash them on {}, then continue",
                            merge.target
                        ),
                        files,
                    });
                }
                if git::host_branch(&ctx.root).await.as_deref() != Some(merge.target.as_str())
                    || git::rev_parse(&ctx.root, "HEAD").await.as_deref() != Some(tip)
                {
                    return Ok(Landing::Moved);
                }
                git::land_in_checkout(
                    &ctx.root,
                    &ctx.worktree.branch,
                    merge.strategy,
                    &merge.message,
                )
                .await
                .map_err(|err| {
                    ServiceError::Conflict(format!("git merge in the main checkout: {err}"))
                })?;
                let landed = git::rev_parse(&ctx.root, "HEAD").await.ok_or_else(|| {
                    ServiceError::Conflict("the main checkout has no HEAD".into())
                })?;
                Ok(Landing::Landed(landed))
            }
            Some(path) => Err(ServiceError::Conflict(format!(
                "{} is checked out at {}. Switch that checkout to another branch, then continue",
                merge.target,
                path.display()
            ))),
            None => {
                let tree = git::run(&ctx.tree, &["rev-parse", "HEAD^{tree}"])
                    .await
                    .map_err(ServiceError::Conflict)?;
                let tree = tree.trim();
                let landed = match merge.strategy {
                    MergeStrategy::Merge => {
                        git::commit_tree(&ctx.root, tree, &[tip, &head], &merge.message).await
                    }
                    MergeStrategy::Squash => {
                        git::commit_tree(&ctx.root, tree, &[tip], &merge.message).await
                    }
                    MergeStrategy::Rebase => Ok(head.clone()),
                }
                .map_err(|err| ServiceError::Conflict(format!("git commit-tree: {err}")))?;
                match git::update_branch(&ctx.root, &merge.target, &landed, current).await {
                    Ok(()) => Ok(Landing::Landed(landed)),
                    // The branch moved, or one of the same name appeared.
                    Err(err) => {
                        tracing::info!(%err, "target moved while landing; integrating again");
                        Ok(Landing::Moved)
                    }
                }
            }
        }
    }

    /// After landing: remove the tree, or keep it on the landed commit.
    async fn finish(
        &self,
        ctx: &Context,
        merge: &MergeRequest,
        landed: &str,
    ) -> Result<MergeStatus, ServiceError> {
        let session = ctx.chat.id;
        let mut note = format!("merged into {} at {}", merge.target, short(landed));
        if let Some(label) = &merge.from_label {
            note.push_str(&format!(" (new branch from {label})"));
        }
        let push = push_hint(&ctx.root, &merge.target).await;
        if merge.remove {
            self.teardown(&ctx.tree, &ctx.root, &CleanupProgress::silent())
                .await;
            if let Err(err) = git::remove(&ctx.root, &ctx.tree, true).await {
                tracing::warn!(%session, %err, "merged worktree was not removed");
            }
            self.drop_container(session).await;
            let _ = std::fs::remove_file(paths::marker_path(&ctx.tree));
            let _ = std::fs::remove_file(paths::log_path(&ctx.tree));
            // `-D`: after a squash or a rebase the branch is not an ancestor of
            // the target, but its work is on the target now.
            if let Err(err) = git::delete_branch(&ctx.root, &ctx.worktree.branch).await {
                tracing::warn!(%session, %err, "merged branch was not deleted");
            }
            git::delete_ref(&ctx.root, &paths::snapshot_ref(session)).await;
            git::forget_undo(&ctx.root, session).await;
            let _ = git::prune(&ctx.root).await;
            let mut worktree = ctx.worktree.clone();
            worktree.state = WorktreeState::Merged;
            worktree.setup_phase = None;
            worktree.phase_started_at = None;
            worktree.message = Some(note);
            worktree.merge = None;
            self.sessions.set_worktree(session, worktree).await?;
        } else {
            // The tree's files already equal the landed commit's, so this moves
            // the branch and changes no file. Without it a later merge would
            // bring the same changes in twice.
            git::reset_hard(&ctx.tree, landed)
                .await
                .map_err(|err| ServiceError::Conflict(format!("git reset: {err}")))?;
            self.sessions.set_worktree_merge(session, None).await?;
            self.sessions
                .set_worktree_state(session, WorktreeState::Ready, None, Some(note))
                .await?;
        }
        tracing::info!(%session, target = %merge.target, commit = %landed, removed = merge.remove, "merge landed");
        Ok(MergeStatus::Merged {
            target: merge.target.clone(),
            commit: landed.to_owned(),
            push,
            removed: merge.remove,
        })
    }
}

/// The workspaces this process is merging in. Released on drop.
pub(super) struct MergeClaim(WorkspaceId);

static MERGING: std::sync::Mutex<Vec<WorkspaceId>> = std::sync::Mutex::new(Vec::new());

impl MergeClaim {
    pub(super) fn take(workspace: WorkspaceId) -> Option<Self> {
        let mut merging = MERGING.lock().unwrap_or_else(|poison| poison.into_inner());
        if merging.contains(&workspace) {
            return None;
        }
        merging.push(workspace);
        Some(Self(workspace))
    }
}

impl Drop for MergeClaim {
    fn drop(&mut self) {
        let mut merging = MERGING.lock().unwrap_or_else(|poison| poison.into_inner());
        merging.retain(|workspace| *workspace != self.0);
    }
}

/// What one landing attempt did.
enum Landing {
    Landed(String),
    /// The target moved since the tree integrated it.
    Moved,
    Blocked {
        message: String,
        files: Vec<String>,
    },
}

/// `git push -u <remote> <target>` when the target has no upstream and the
/// repository has a remote. robi does not push.
async fn push_hint(root: &Path, target: &str) -> Option<String> {
    let upstream = format!("{target}@{{upstream}}");
    if git::run(
        root,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            &upstream,
        ],
    )
    .await
    .is_ok()
    {
        return None;
    }
    let remotes = git::run(root, &["remote"]).await.ok()?;
    let remote = remotes
        .lines()
        .find(|name| *name == "origin")
        .or_else(|| remotes.lines().next())?
        .trim()
        .to_owned();
    Some(format!("git push -u {remote} {target}"))
}

/// The files among `files` that still hold a conflict marker.
async fn with_markers(tree: &Path, files: &[String]) -> Vec<String> {
    let tree = tree.to_path_buf();
    let files = files.to_vec();
    blocking(move || {
        Ok(files
            .into_iter()
            .filter(|file| {
                std::fs::read(tree.join(file)).is_ok_and(|bytes| {
                    String::from_utf8_lossy(&bytes)
                        .lines()
                        .any(|line| line.starts_with("<<<<<<< ") || line.starts_with(">>>>>>> "))
                })
            })
            .collect())
    })
    .await
    .unwrap_or_default()
}

fn default_message(chat: &ChatSession, branch: &str) -> String {
    match chat.title.as_deref().map(str::trim) {
        Some(title) if !title.is_empty() => title.to_owned(),
        _ => format!("Merge {branch}"),
    }
}

/// Where **Sync with base** rebases onto, as `(label, full ref)`, after
/// fetching it when it is a remote branch.
///
/// The recorded base ref decides: `origin/main` fetches `main` from `origin`;
/// a local branch with an upstream fetches the upstream; a local branch
/// without one is used as it is. `HEAD` and a bare commit use the main
/// checkout's branch the same way.
pub(super) async fn sync_target(root: &Path, base_ref: &str) -> Result<(String, String), String> {
    let remotes = git::remotes(root).await;
    let base_ref = base_ref.trim();
    let local = if base_ref.is_empty()
        || base_ref == "HEAD"
        || git::rev_parse(root, &format!("refs/heads/{base_ref}"))
            .await
            .is_none()
    {
        None
    } else {
        Some(base_ref.to_owned())
    };
    let remote_branch = |name: &str| -> Option<(String, String)> {
        let (remote, branch) = name.split_once('/')?;
        remotes
            .iter()
            .any(|known| known == remote)
            .then(|| (remote.to_owned(), branch.to_owned()))
    };
    // A remote branch named directly.
    if local.is_none() {
        if let Some((remote, branch)) = remote_branch(base_ref) {
            return fetched(root, &remote, &branch).await;
        }
    }
    let branch = match local {
        Some(branch) => branch,
        None => git::host_branch(root).await.ok_or_else(|| {
            "the base is not a branch and the main checkout has none checked out, so there is nothing to sync with".to_owned()
        })?,
    };
    if let Some(upstream) = git::upstream_of(root, &branch).await {
        if let Some((remote, remote_name)) = remote_branch(&upstream) {
            return fetched(root, &remote, &remote_name).await;
        }
    }
    Ok((branch.clone(), format!("refs/heads/{branch}")))
}

async fn fetched(root: &Path, remote: &str, branch: &str) -> Result<(String, String), String> {
    git::fetch(root, remote, branch)
        .await
        .map_err(|err| format!("git fetch {remote} {branch}: {err}"))?;
    Ok((
        format!("{remote}/{branch}"),
        format!("refs/remotes/{remote}/{branch}"),
    ))
}

fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

fn same_path(a: &Path, b: &Path) -> bool {
    let a = a.canonicalize().unwrap_or_else(|_| a.to_path_buf());
    let b = b.canonicalize().unwrap_or_else(|_| b.to_path_buf());
    a == b
}
