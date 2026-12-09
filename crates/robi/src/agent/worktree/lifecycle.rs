//! What happens to a tree after it is made: the list, removal that keeps the
//! chat, leftover directories, and the idle job.
//!
//! Removal here is [`Worktrees::park`]: the tree goes, the chat and the branch
//! stay, and uncommitted work is saved under a snapshot ref. The next send makes
//! the tree again (see `Worktrees::begin`). The session delete keeps its own,
//! harder path in `Worktrees::remove`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures_util::stream::{self, StreamExt};
use robi_core::ids::{SessionId, WorkspaceId};

use crate::agent::worktree::service::{blocking, canonical, Worktrees};
use crate::agent::worktree::{git, paths};
use crate::domain::chat_session::lease::{Resource, Scope};
use crate::domain::chat_session::model::{ChatSession, Worktree, WorktreeState};
use crate::domain::error::ServiceError;
use crate::domain::settings::keys;

/// How many trees the list reads with `git` at once.
const LIST_PARALLEL: usize = 4;

/// Every worktree in a workspace, for the list in both front ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeList {
    /// The workspace can hold worktrees: it is a git repository, or it already
    /// has trees or leftovers from them.
    pub enabled: bool,
    /// `worktree_max_per_workspace`.
    pub max: u32,
    /// Trees that count against `max`.
    pub used: usize,
    /// `worktree_idle_days`; `0` means the idle job is off.
    pub idle_days: u32,
    /// The branch the main checkout has checked out.
    pub host_branch: Option<String>,
    pub entries: Vec<WorktreeEntry>,
    pub orphans: Vec<Orphan>,
}

/// One session's tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    pub session: SessionId,
    pub title: Option<String>,
    pub worktree: Worktree,
    pub last_used_at: DateTime<Utc>,
    /// The latest of `last_used_at` and the tree's own git activity.
    pub last_active_at: DateTime<Utc>,
    /// The directory exists and git calls it a worktree.
    pub on_disk: bool,
    /// `None` when `git` could not say.
    pub uncommitted: Option<usize>,
    pub commits: Option<usize>,
    /// Commits the host branch has that the session branch does not.
    pub behind: Option<usize>,
    /// `merge`, `rebase`, or `cherry_pick` when git is mid-operation in the tree.
    pub in_progress: Option<&'static str>,
    /// When the idle job will remove the tree, if it is on and would.
    pub prune_at: Option<DateTime<Utc>>,
}

/// A directory under `.robi/worktrees` that no session's tree accounts for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    /// The directory's name, which the remove route takes.
    pub name: String,
    pub path: String,
    /// Git still lists it as a worktree.
    pub registered: bool,
    /// The directory is gone and only git's record remains.
    pub missing: bool,
}

/// What the idle job did with one session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pruned {
    pub session: SessionId,
    pub idle_days: i64,
}

impl Worktrees {
    /// `worktree_max_per_workspace`, as `check_cap` reads it.
    pub async fn max_worktrees(&self) -> u32 {
        let default = keys::DEFAULT_WORKTREE_MAX_PER_WORKSPACE
            .parse()
            .unwrap_or(8);
        match self.setting(keys::WORKTREE_MAX_PER_WORKSPACE).await {
            Some(value) => keys::parse_bounded(Some(&value), default, keys::WORKTREE_MAX_LIMIT),
            None => default,
        }
    }

    /// `worktree_idle_days`. A value that does not parse reads as the default.
    pub async fn idle_days(&self) -> u32 {
        let default = keys::DEFAULT_WORKTREE_IDLE_DAYS.parse().unwrap_or(14);
        match self.setting(keys::WORKTREE_IDLE_DAYS).await {
            Some(value) => value
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|days| *days <= keys::WORKTREE_IDLE_DAYS_LIMIT)
                .unwrap_or(default),
            None => default,
        }
    }

    /// Every tree in a workspace, what each holds, and the leftovers.
    pub async fn list(&self, workspace: WorkspaceId) -> Result<WorktreeList, ServiceError> {
        let workspace_row = self.workspace(workspace).await?;
        let root = canonical(&workspace_row.root);
        let max = self.max_worktrees().await;
        let idle_days = self.idle_days().await;
        let sessions = self
            .sessions
            .repository
            .list_chat_sessions(Some(workspace))
            .await?;
        let is_repo = git::toplevel(&root).await.is_ok();
        let host_branch = if is_repo {
            git::host_branch(&root).await
        } else {
            None
        };

        let mut listed: Vec<ChatSession> = Vec::new();
        for chat in sessions.iter() {
            let Some(worktree) = &chat.worktree else {
                continue;
            };
            let keep = worktree.state.holds_a_worktree()
                || (worktree.state == WorktreeState::Removed
                    && !worktree.branch.is_empty()
                    && is_repo
                    && git::branch_exists(&root, &worktree.branch).await);
            if keep {
                listed.push(chat.clone());
            }
        }
        let used = listed
            .iter()
            .filter(|chat| {
                chat.worktree
                    .as_ref()
                    .is_some_and(|worktree| worktree.state.holds_a_worktree())
            })
            .count();

        let root_for_entries = root.clone();
        let host = host_branch.clone();
        let mut entries: Vec<WorktreeEntry> = stream::iter(listed)
            .map(|chat| {
                let root = root_for_entries.clone();
                let host = host.clone();
                async move { entry(chat, &root, host.as_deref(), idle_days).await }
            })
            .buffered(LIST_PARALLEL)
            .collect()
            .await;
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.last_used_at));

        let orphans = if is_repo {
            self.orphans(&root, &sessions).await
        } else {
            Vec::new()
        };
        Ok(WorktreeList {
            // A repository is the only requirement: the `[worktrees]` table
            // adds setup, not the ability to make a tree.
            enabled: is_repo || !entries.is_empty() || !orphans.is_empty(),
            max,
            used,
            idle_days,
            host_branch,
            entries,
            orphans,
        })
    }

    /// Directories under `.robi/worktrees` and git records there that no
    /// session's live tree accounts for.
    async fn orphans(&self, root: &Path, sessions: &[ChatSession]) -> Vec<Orphan> {
        let dir = paths::workspace_dir(root);
        let owned: HashSet<PathBuf> = sessions
            .iter()
            .filter_map(|chat| chat.worktree.as_ref())
            .filter(|worktree| worktree.state.holds_a_worktree() && !worktree.path.is_empty())
            .map(|worktree| normalise(Path::new(&worktree.path)))
            .collect();
        let read_dir = dir.clone();
        let names = blocking(move || {
            let entries = match std::fs::read_dir(&read_dir) {
                Ok(entries) => entries,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
                Err(err) => return Err(err.to_string()),
            };
            Ok(entries
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>())
        })
        .await
        .unwrap_or_default();
        let listed = git::worktree_list(root).await.unwrap_or_default();
        let mut orphans = Vec::new();
        for name in names {
            let path = dir.join(&name);
            if owned.contains(&normalise(&path)) {
                continue;
            }
            let registered = listed
                .iter()
                .any(|entry| normalise(&entry.path) == normalise(&path));
            orphans.push(Orphan {
                name,
                path: path.display().to_string(),
                registered,
                missing: false,
            });
        }
        for entry in listed.iter().filter(|entry| entry.prunable) {
            let Ok(relative) = entry.path.strip_prefix(&dir) else {
                continue;
            };
            let name = relative.to_string_lossy().into_owned();
            if orphans.iter().any(|orphan| orphan.name == name)
                || owned.contains(&normalise(&entry.path))
            {
                continue;
            }
            orphans.push(Orphan {
                name,
                path: entry.path.display().to_string(),
                registered: true,
                missing: true,
            });
        }
        orphans.sort_by(|a, b| a.name.cmp(&b.name));
        orphans
    }

    /// Remove a leftover directory by name. Only a single path component under
    /// `.robi/worktrees` is accepted, and only one no session's tree owns.
    pub async fn remove_orphan(
        &self,
        workspace: WorkspaceId,
        name: &str,
    ) -> Result<(), ServiceError> {
        if name.is_empty()
            || name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
            || name.contains('\0')
        {
            return Err(ServiceError::BadRequest(format!(
                "`{name}` is not a directory name under .robi/worktrees"
            )));
        }
        let workspace_row = self.workspace(workspace).await?;
        let root = canonical(&workspace_row.root);
        let sessions = self
            .sessions
            .repository
            .list_chat_sessions(Some(workspace))
            .await?;
        let known = self.orphans(&root, &sessions).await;
        let Some(orphan) = known.into_iter().find(|orphan| orphan.name == name) else {
            return Err(ServiceError::NotFound(format!(
                "{name} is not a leftover worktree directory"
            )));
        };
        let path = PathBuf::from(&orphan.path);
        if orphan.registered && !orphan.missing {
            if let Err(err) = git::remove(&root, &path, true).await {
                tracing::warn!(%err, path = %path.display(), "git worktree remove failed; deleting the directory");
            }
        }
        if path.exists() {
            let remove = path.clone();
            blocking(move || std::fs::remove_dir_all(&remove).map_err(|err| err.to_string()))
                .await
                .map_err(|err| {
                    ServiceError::Conflict(format!("could not delete {}: {err}", path.display()))
                })?;
        }
        let _ = std::fs::remove_file(paths::marker_path(&path));
        let _ = std::fs::remove_file(paths::log_path(&path));
        if let Err(err) = git::prune(&root).await {
            tracing::warn!(%err, "git worktree prune failed");
        }
        Ok(())
    }

    /// Remove a session's tree from disk and keep the chat and the branch.
    ///
    /// Uncommitted work, untracked files included, is saved under
    /// [`paths::snapshot_ref`] first, and the next send restores it. The caller
    /// checks that no turn runs in this process; the `Turn` lease keeps
    /// another process's turn out.
    pub async fn park(
        &self,
        session: SessionId,
        message: Option<String>,
    ) -> Result<ParkResult, ServiceError> {
        let _guard = self
            .sessions
            .locks
            .try_acquire(&Resource::Session(session), Scope::Turn)
            .map_err(|error| error.conflict())?;
        let (chat, root, _) = self.context(session).await?;
        let Some(worktree) = chat.worktree.clone() else {
            return Err(ServiceError::NotFound(format!("{session} has no worktree")));
        };
        if !worktree.state.holds_a_worktree() {
            return Err(ServiceError::Conflict(
                "this session's worktree is already removed".into(),
            ));
        }
        if worktree.state == WorktreeState::Preparing {
            return Err(ServiceError::Conflict(
                "the worktree is being set up. Wait for it to finish, then remove it".into(),
            ));
        }
        if worktree.merge.is_some() {
            return Err(ServiceError::Conflict(
                "a merge is in progress in this worktree. Finish or abort it first".into(),
            ));
        }
        let path = PathBuf::from(&worktree.path);
        let mut result = ParkResult::default();
        if !worktree.path.is_empty() && path.is_dir() {
            if git::in_progress(&path).await.is_some() {
                return Err(ServiceError::Conflict(
                    "git is in the middle of a merge or rebase in this worktree. Finish or abort it first".into(),
                ));
            }
            let reference = paths::snapshot_ref(session);
            match git::snapshot(&path, &reference).await {
                Ok(Some(commit)) => {
                    result.snapshot = Some(commit);
                    result.uncommitted = git::dirty_files(&path)
                        .await
                        .map(|files| files.len())
                        .unwrap_or(0);
                }
                Ok(None) => {}
                Err(err) => {
                    return Err(ServiceError::Conflict(format!(
                        "the uncommitted work could not be saved, so the worktree was kept: {err}"
                    )));
                }
            }
            self.teardown(&path, &root).await;
            git::remove(&root, &path, true)
                .await
                .map_err(|err| ServiceError::Conflict(format!("git worktree remove: {err}")))?;
        }
        self.drop_container(session).await;
        let _ = std::fs::remove_file(paths::marker_path(&path));
        let _ = std::fs::remove_file(paths::log_path(&path));
        if let Err(err) = git::prune(&root).await {
            tracing::warn!(%session, %err, "git worktree prune failed");
        }
        self.sessions
            .set_worktree_state(session, WorktreeState::Removed, None, message)
            .await?;
        tracing::info!(%session, branch = %worktree.branch, snapshot = ?result.snapshot, "worktree removed; chat kept");
        Ok(result)
    }

    /// Clean up after a session whose tree is already off disk, when the
    /// session itself is deleted: the snapshot ref, and the branch unless it
    /// has commits.
    pub async fn forget_parked(
        &self,
        worktree: &Worktree,
        session: SessionId,
        workspace_root: &Path,
    ) {
        git::delete_ref(workspace_root, &paths::snapshot_ref(session)).await;
        if worktree.branch.is_empty() || !git::branch_exists(workspace_root, &worktree.branch).await
        {
            return;
        }
        let commits = if worktree.base.is_empty() {
            0
        } else {
            git::branch_commits(workspace_root, &worktree.base, &worktree.branch)
                .await
                .unwrap_or(1)
        };
        if commits == 0 {
            if let Err(err) = git::delete_branch(workspace_root, &worktree.branch).await {
                tracing::warn!(%session, %err, "worktree branch was not deleted");
            }
        }
    }

    /// One pass of the idle job: remove every tree idle for longer than
    /// `worktree_idle_days`, as **Remove** does.
    ///
    /// `busy` holds the sessions this process is running or preparing. Another
    /// process's turn holds the session's `Turn` lease, which [`Self::park`]
    /// fails to take, so that session is skipped too.
    pub async fn prune_idle(&self, now: DateTime<Utc>, busy: &HashSet<SessionId>) -> Vec<Pruned> {
        let days = self.idle_days().await;
        if days == 0 {
            return Vec::new();
        }
        let Ok(_pass) = self
            .sessions
            .locks
            .try_acquire(&Resource::WorktreePrune, Scope::Turn)
        else {
            tracing::debug!("another process is running the idle worktree job");
            return Vec::new();
        };
        let sessions = match self.sessions.repository.list_chat_sessions(None).await {
            Ok(sessions) => sessions,
            Err(err) => {
                tracing::warn!(%err, "idle worktree job could not list sessions");
                return Vec::new();
            }
        };
        let limit = chrono::Duration::days(i64::from(days));
        let mut pruned = Vec::new();
        let mut roots: HashSet<PathBuf> = HashSet::new();
        for chat in sessions {
            let Some(worktree) = &chat.worktree else {
                continue;
            };
            if !worktree.state.holds_a_worktree()
                || worktree.state == WorktreeState::Preparing
                || worktree.merge.is_some()
                || busy.contains(&chat.id)
                || worktree.path.is_empty()
            {
                continue;
            }
            let path = PathBuf::from(&worktree.path);
            if path.is_dir() && git::in_progress(&path).await.is_some() {
                continue;
            }
            let active = last_active(&chat, &path).await;
            let idle = now.signed_duration_since(active);
            if idle < limit {
                continue;
            }
            let idle_days = idle.num_days();
            let message = format!(
                "removed after {idle_days} days idle (worktree_idle_days = {days}). Sending a message makes it again"
            );
            match self.park(chat.id, Some(message)).await {
                Ok(_) => {
                    tracing::info!(session = %chat.id, idle_days, "idle worktree removed");
                    if let Ok(workspace) = self.workspace(chat.workspace_id).await {
                        roots.insert(canonical(&workspace.root));
                    }
                    pruned.push(Pruned {
                        session: chat.id,
                        idle_days,
                    });
                }
                Err(err) => {
                    tracing::info!(session = %chat.id, %err, "idle worktree kept");
                }
            }
        }
        for root in roots {
            let _ = git::prune(&root).await;
        }
        pruned
    }

    /// `git worktree prune` once in every workspace that has a `[worktrees]`
    /// table or a session with a tree. Called at startup; it drops git's records
    /// of trees whose directories are gone, and touches no directory.
    ///
    /// The session check is what finds a tree in a workspace with no table,
    /// which is now the common case. It skips `git` in the workspaces that have
    /// never used a worktree.
    pub async fn prune_records(&self) {
        let Ok(workspaces) = self.sessions.workspaces.list_workspaces().await else {
            return;
        };
        for workspace in workspaces {
            let root = canonical(&workspace.root);
            let configured = matches!(self.load(&root).await, Ok(Some(_)));
            let has_trees = configured
                || self
                    .sessions
                    .repository
                    .list_chat_sessions(Some(workspace.id))
                    .await
                    .map(|sessions| sessions.iter().any(|chat| chat.worktree.is_some()))
                    .unwrap_or(false);
            if has_trees {
                if let Err(err) = git::prune(&root).await {
                    tracing::debug!(root = %root.display(), %err, "git worktree prune failed");
                }
            }
        }
    }
}

/// What [`Worktrees::park`] saved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParkResult {
    /// The snapshot commit, when there was uncommitted work.
    pub snapshot: Option<String>,
    /// How many paths were uncommitted.
    pub uncommitted: usize,
}

/// One list entry: what the tree holds, read with `git` where it is on disk.
async fn entry(
    chat: ChatSession,
    root: &Path,
    host: Option<&str>,
    idle_days: u32,
) -> WorktreeEntry {
    let worktree = chat
        .worktree
        .clone()
        .expect("listed sessions have a worktree");
    let path = PathBuf::from(&worktree.path);
    let on_disk = worktree.state.holds_a_worktree()
        && !worktree.path.is_empty()
        && git::is_worktree(&path).await;
    let (uncommitted, commits, in_progress) = if on_disk {
        let counts = git::counts(&path, &worktree.base).await.ok();
        let in_progress = git::in_progress(&path).await.map(|what| match what {
            git::InProgress::Merge => "merge",
            git::InProgress::Rebase { .. } => "rebase",
            git::InProgress::CherryPick => "cherry_pick",
        });
        (
            counts.map(|counts| counts.uncommitted),
            counts.map(|counts| counts.commits),
            in_progress,
        )
    } else if !worktree.branch.is_empty() && !worktree.base.is_empty() {
        (
            None,
            git::branch_commits(root, &worktree.base, &worktree.branch).await,
            None,
        )
    } else {
        (None, None, None)
    };
    let behind = match host {
        Some(host) if !worktree.branch.is_empty() && host != worktree.branch => {
            git::behind(root, &worktree.branch, host).await
        }
        _ => None,
    };
    let last_active_at = if on_disk {
        last_active(&chat, &path).await
    } else {
        chat.last_used_at
    };
    let prune_at = (idle_days > 0 && worktree.state.holds_a_worktree() && worktree.merge.is_none())
        .then(|| last_active_at + chrono::Duration::days(i64::from(idle_days)));
    WorktreeEntry {
        session: chat.id,
        title: chat.title.clone(),
        last_used_at: chat.last_used_at,
        last_active_at,
        worktree,
        on_disk,
        uncommitted,
        commits,
        behind,
        in_progress,
        prune_at,
    }
}

/// The latest of the session's last use and the tree's own git activity.
async fn last_active(chat: &ChatSession, path: &Path) -> DateTime<Utc> {
    let tree = path.to_path_buf();
    let activity = blocking(move || Ok(git::last_activity(&tree)))
        .await
        .ok()
        .flatten()
        .map(DateTime::<Utc>::from);
    match activity {
        Some(activity) if activity > chat.last_used_at => activity,
        _ => chat.last_used_at,
    }
}

/// A path compared as git and the row write it: canonical when it exists.
fn normalise(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// How often the idle job runs, and how long after start its first pass waits.
pub const PRUNE_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
pub const PRUNE_FIRST_DELAY: Duration = Duration::from_secs(5 * 60);

/// Start the idle job on the current runtime. It ends with the process.
///
/// First it drops git's records of trees whose directories are gone, in each
/// workspace with a `[worktrees]` table or a session that has a tree. Then, [`PRUNE_FIRST_DELAY`] after
/// start and every [`PRUNE_INTERVAL`] after that, it runs one pass of
/// [`Worktrees::prune_idle`], skipping the sessions `runtime` is busy with.
pub fn spawn_idle_job(
    worktrees: std::sync::Arc<Worktrees>,
    runtime: std::sync::Arc<dyn crate::domain::chat_message::runtime::ChatRuntime>,
) {
    tokio::spawn(async move {
        worktrees.prune_records().await;
        let start = tokio::time::Instant::now() + PRUNE_FIRST_DELAY;
        let mut ticker = tokio::time::interval_at(start, PRUNE_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let busy: HashSet<SessionId> = runtime.busy_session_ids().await.into_iter().collect();
            let pruned = worktrees.prune_idle(Utc::now(), &busy).await;
            if !pruned.is_empty() {
                tracing::info!(count = pruned.len(), "idle worktree job removed trees");
            }
        }
    });
}
