//! Branch names the user chooses: at create, and with a rename before the
//! first push.
//!
//! A generated name is `<prefix><short id>` and is renamed once from the first
//! title (`Worktrees::rename_branch`). A name the user typed is used as is,
//! with no prefix, and robi never renames it. A name that already exists as a
//! local or remote branch is checked out instead of made, and robi never
//! deletes it.

use std::path::{Path, PathBuf};

use robi_core::ids::{SessionId, WorkspaceId};

use crate::agent::worktree::service::{canonical, refusal, removing, Detail, Worktrees};
use crate::agent::worktree::{config, git};
use crate::domain::chat_session::model::{BranchSource, ChatSession, WorktreeState};
use crate::domain::error::ServiceError;
use crate::domain::settings::keys;

impl Worktrees {
    /// Check a branch name typed for a new worktree in `workspace`, before the
    /// session exists. Returns the trimmed name, or `None` when the field was
    /// empty.
    ///
    /// A workspace that cannot hold a worktree accepts any name: the session
    /// will work in the root and the name is never used.
    pub async fn check_requested_branch(
        &self,
        workspace: WorkspaceId,
        name: Option<&str>,
    ) -> Result<Option<String>, ServiceError> {
        let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) else {
            return Ok(None);
        };
        let root = canonical(&self.workspace(workspace).await?.root);
        if refusal(&root).await.is_some() {
            return Ok(Some(name.to_owned()));
        }
        let table = self.load(&root).await?;
        self.check_branch(workspace, None, &root, table.as_ref(), name)
            .await?;
        Ok(Some(name.to_owned()))
    }

    /// Whether `name` is a branch that existed before this session: a local
    /// branch, or one only a remote has.
    pub(super) async fn chosen_source(&self, root: &Path, name: &str) -> BranchSource {
        if git::branch_exists(root, name).await || git::remote_branch(root, name).await.is_some() {
            BranchSource::Existing
        } else {
            BranchSource::User
        }
    }

    /// Every rule a typed branch name must pass, in the order the user should
    /// hear about them. `session` is the session being renamed, if any, which
    /// may keep its own name.
    async fn check_branch(
        &self,
        workspace: WorkspaceId,
        session: Option<SessionId>,
        root: &Path,
        table: Option<&config::Resolved>,
        name: &str,
    ) -> Result<(), ServiceError> {
        if !git::valid_branch_name(root, name).await {
            return Err(ServiceError::BadRequest(format!(
                "`{name}` is not a valid branch name"
            )));
        }
        let setting = self.setting(keys::WORKTREE_BRANCH_PATTERN).await;
        let pattern = keys::worktree_branch_pattern(
            table.and_then(|table| table.branch_pattern.as_deref()),
            setting.as_deref(),
        );
        let from_table = table.is_some_and(|table| table.branch_pattern.is_some());
        let compiled = keys::branch_pattern(&pattern).map_err(|err| {
            if from_table {
                ServiceError::BadRequest(format!(".robi/sandbox.toml: {err}"))
            } else {
                ServiceError::BadRequest(err)
            }
        })?;
        if let Some(regex) = compiled {
            if !regex.is_match(name) {
                let source = if from_table {
                    "branch_pattern in .robi/sandbox.toml"
                } else {
                    "the worktree_branch_pattern setting"
                };
                return Err(ServiceError::BadRequest(format!(
                    "`{name}` does not match `{pattern}`, from {source}"
                )));
            }
        }
        if let Some(holder) = self.branch_holder(workspace, session, name).await? {
            return Err(ServiceError::Conflict(format!(
                "`{name}` is the branch of session \"{}\". Pick another name",
                holder.title.as_deref().unwrap_or("Untitled")
            )));
        }
        if let Some(path) = checked_out_at(root, name).await {
            return Err(ServiceError::Conflict(format!(
                "`{name}` is checked out at {}. Switch that checkout to another branch, or pick another name",
                path.display()
            )));
        }
        Ok(())
    }

    /// Another session in the workspace whose row still owns `branch`: any
    /// state but `root` and `merged`, since a removed tree is made again from
    /// its branch.
    async fn branch_holder(
        &self,
        workspace: WorkspaceId,
        session: Option<SessionId>,
        branch: &str,
    ) -> Result<Option<ChatSession>, ServiceError> {
        let sessions = self
            .sessions
            .repository
            .list_chat_sessions(Some(workspace))
            .await?;
        Ok(sessions.into_iter().find(|chat| {
            Some(chat.id) != session
                && chat.deleting_at.is_none()
                && chat.worktree.as_ref().is_some_and(|worktree| {
                    worktree.branch == branch
                        && !matches!(worktree.state, WorktreeState::Root | WorktreeState::Merged)
                })
        }))
    }

    /// Rename the session's branch to a name the user typed. Allowed while the
    /// tree is ready and the branch has no upstream, the same guard the
    /// title rename uses. The name is never renamed by robi afterwards.
    pub async fn rename_branch_to(
        &self,
        session: SessionId,
        name: &str,
    ) -> Result<Detail, ServiceError> {
        let name = name.trim();
        let (chat, root, table) = self.context(session).await?;
        chat.ensure_not_deleting()?;
        let worktree = chat
            .worktree
            .clone()
            .ok_or_else(|| ServiceError::NotFound(format!("{session} has no worktree")))?;
        match worktree.state {
            WorktreeState::Ready => {}
            WorktreeState::Removing => return Err(removing()),
            _ => {
                return Err(ServiceError::Conflict(
                    "the branch can be renamed once the worktree is ready".into(),
                ))
            }
        }
        if worktree.merge.is_some() {
            return Err(ServiceError::Conflict(
                "a merge is in progress. Finish or abort it first".into(),
            ));
        }
        if worktree.branch_source == BranchSource::Existing {
            return Err(ServiceError::Conflict(format!(
                "`{}` existed before this session, so robi does not rename it",
                worktree.branch
            )));
        }
        let tree = PathBuf::from(&worktree.path);
        if !tree.exists() {
            return Err(ServiceError::Conflict(
                "the worktree is not on disk. Send a message to make it again".into(),
            ));
        }
        if git::has_upstream(&tree).await {
            return Err(ServiceError::Conflict(format!(
                "`{}` has been pushed, so robi does not rename it",
                worktree.branch
            )));
        }
        if name == worktree.branch {
            if worktree.branch_source != BranchSource::User {
                self.sessions
                    .set_worktree_branch(session, name.to_owned(), BranchSource::User)
                    .await?;
            }
            return self.detail(session).await;
        }
        self.check_branch(
            chat.workspace_id,
            Some(session),
            &root,
            table.as_ref(),
            name,
        )
        .await?;
        if git::branch_exists(&root, name).await {
            return Err(ServiceError::Conflict(format!(
                "a branch named `{name}` already exists. Pick another name"
            )));
        }
        git::rename_branch(&tree, name)
            .await
            .map_err(|err| ServiceError::Conflict(format!("git branch -m: {err}")))?;
        self.sessions
            .set_worktree_branch(session, name.to_owned(), BranchSource::User)
            .await?;
        tracing::info!(%session, branch = name, "worktree branch renamed by the user");
        self.detail(session).await
    }
}

/// Where `branch` is checked out, the main checkout included.
async fn checked_out_at(root: &Path, branch: &str) -> Option<PathBuf> {
    git::worktree_list(root)
        .await
        .ok()?
        .into_iter()
        .find(|entry| !entry.prunable && entry.branch.as_deref() == Some(branch))
        .map(|entry| entry.path)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::agent::worktree::git;
    use crate::agent::worktree::service::tests::build::{git as run_git, harness, repo, row};
    use crate::agent::worktree::service::{Preparation, Worktrees};
    use crate::domain::chat_session::cleanup::CleanupProgress;
    use crate::domain::chat_session::model::{
        AgentMode, BranchSource, CreateChatSessionCommand, WorktreeState,
    };
    use crate::domain::error::ServiceError;
    use crate::domain::settings::keys;
    use robi_core::ids::{SessionId, WorkspaceId};

    async fn workspace(worktrees: &Worktrees, session: SessionId) -> WorkspaceId {
        worktrees
            .sessions
            .get_chat_session(session)
            .await
            .unwrap()
            .workspace_id
    }

    async fn another(worktrees: &Worktrees, workspace: WorkspaceId) -> SessionId {
        worktrees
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
            .id
    }

    /// Check, record, and build, the way create and the first send do.
    async fn make(worktrees: &Worktrees, session: SessionId, name: &str) {
        let workspace = workspace(worktrees, session).await;
        let name = worktrees
            .check_requested_branch(workspace, Some(name))
            .await
            .unwrap();
        worktrees.request(session, name).await.unwrap();
        assert_eq!(worktrees.build(session).await.unwrap(), Preparation::Ready);
    }

    fn current_branch(tree: &str) -> String {
        let out = std::process::Command::new("git")
            .args(["branch", "--show-current"])
            .current_dir(tree)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn message(err: ServiceError) -> String {
        match err {
            ServiceError::BadRequest(message) | ServiceError::Conflict(message) => message,
            other => panic!("unexpected error {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_typed_name_is_used_as_is_and_the_title_does_not_rename_it() {
        let root = repo("branch-typed", "[worktrees]\nbranch_prefix = \"team/\"\n");
        let (worktrees, session) = harness(&root).await;
        make(&worktrees, session, "  ENG-123  ").await;
        let made = row(&worktrees, session).await;
        assert_eq!(made.branch, "ENG-123", "trimmed, and no prefix");
        assert_eq!(made.branch_source, BranchSource::User);
        assert_eq!(current_branch(&made.path), "ENG-123");

        worktrees.rename_branch(session, "Fix the retry loop").await;
        assert_eq!(row(&worktrees, session).await.branch, "ENG-123");
    }

    #[tokio::test]
    async fn an_empty_name_lets_robi_name_the_branch() {
        let root = repo("branch-empty", "[worktrees]\n");
        let (worktrees, session) = harness(&root).await;
        make(&worktrees, session, "   ").await;
        let made = row(&worktrees, session).await;
        assert!(made.branch.starts_with("robi/"), "{}", made.branch);
        assert_eq!(made.branch_source, BranchSource::Generated);
    }

    #[tokio::test]
    async fn names_git_or_the_pattern_refuses_are_rejected() {
        let root = repo("branch-rules", "[worktrees]\n");
        let (worktrees, session) = harness(&root).await;
        let workspace = workspace(&worktrees, session).await;
        let check = |name: &'static str| {
            let worktrees = &worktrees;
            async move {
                worktrees
                    .check_requested_branch(workspace, Some(name))
                    .await
            }
        };

        for bad in ["has space", "-flag", "a..b", "ends.lock"] {
            let err = message(check(bad).await.unwrap_err());
            assert!(err.contains("not a valid branch name"), "{bad}: {err}");
        }

        worktrees
            .settings
            .as_ref()
            .unwrap()
            .set(
                keys::WORKTREE_BRANCH_PATTERN,
                "(ENG|OPS)-\\d+".to_owned(),
                false,
            )
            .await
            .unwrap();
        let err = message(check("eng-123").await.unwrap_err());
        assert!(err.contains("does not match `(ENG|OPS)-\\d+`"), "{err}");
        assert!(err.contains("worktree_branch_pattern setting"), "{err}");
        // The pattern matches the whole name, not a part of it.
        assert!(check("ENG-123-extra").await.is_err());
        assert_eq!(check("OPS-9").await.unwrap().as_deref(), Some("OPS-9"));

        // The table wins over the setting, and an empty one turns it off.
        crate::agent::worktree::service::tests::build::write_table(
            &root,
            "[worktrees]\nbranch_pattern = \"\"\n",
        );
        assert!(check("anything-goes").await.is_ok());
        crate::agent::worktree::service::tests::build::write_table(
            &root,
            "[worktrees]\nbranch_pattern = \"feat/.+\"\n",
        );
        let err = message(check("OPS-9").await.unwrap_err());
        assert!(
            err.contains("branch_pattern in .robi/sandbox.toml"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn a_branch_checked_out_or_owned_by_another_session_is_refused() {
        let root = repo("branch-taken", "[worktrees]\n");
        let (worktrees, first) = harness(&root).await;
        let workspace = workspace(&worktrees, first).await;

        let main = current_branch(root.to_str().unwrap());
        let err = message(
            worktrees
                .check_requested_branch(workspace, Some(&main))
                .await
                .unwrap_err(),
        );
        assert!(err.contains("is checked out at"), "{err}");

        make(&worktrees, first, "ENG-1").await;
        worktrees
            .sessions
            .set_title_if_unset(first, "First".into())
            .await
            .unwrap();
        // Removed, the tree is gone but the row still owns its branch.
        worktrees
            .sessions
            .set_worktree_state(first, WorktreeState::Removed, None, None)
            .await
            .unwrap();
        let err = message(
            worktrees
                .check_requested_branch(workspace, Some("ENG-1"))
                .await
                .unwrap_err(),
        );
        assert!(err.contains("the branch of session \"First\""), "{err}");
    }

    #[tokio::test]
    async fn an_existing_local_branch_is_checked_out_and_never_deleted() {
        let root = repo("branch-existing", "[worktrees]\n");
        run_git(&root, &["branch", "ENG-7"]);
        let (worktrees, session) = harness(&root).await;
        make(&worktrees, session, "ENG-7").await;
        let made = row(&worktrees, session).await;
        assert_eq!(made.branch_source, BranchSource::Existing);
        assert_eq!(current_branch(&made.path), "ENG-7");

        let err = message(
            worktrees
                .rename_branch_to(session, "ENG-8")
                .await
                .unwrap_err(),
        );
        assert!(err.contains("existed before this session"), "{err}");

        // No commits of its own, which would delete a generated branch.
        let removal = worktrees
            .remove(session, &made, &root, &CleanupProgress::silent())
            .await
            .unwrap();
        assert!(removal.kept_branch);
        assert!(git::branch_exists(&root, "ENG-7").await);
    }

    #[tokio::test]
    async fn a_branch_only_the_remote_has_becomes_a_tracking_branch() {
        let root = repo("branch-remote", "[worktrees]\n");
        let remote = root.with_file_name("branch-remote-origin.git");
        let _ = std::fs::remove_dir_all(&remote);
        run_git(
            root.parent().unwrap(),
            &["init", "-q", "--bare", remote.to_str().unwrap()],
        );
        run_git(
            &root,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        run_git(&root, &["push", "-q", "origin", "HEAD:refs/heads/ENG-42"]);
        run_git(&root, &["fetch", "-q", "origin"]);
        assert!(!git::branch_exists(&root, "ENG-42").await);

        let (worktrees, session) = harness(&root).await;
        make(&worktrees, session, "ENG-42").await;
        let made = row(&worktrees, session).await;
        assert_eq!(made.branch_source, BranchSource::Existing);
        assert!(git::has_upstream(Path::new(&made.path)).await);
    }

    #[tokio::test]
    async fn a_rename_takes_the_name_until_the_branch_is_pushed() {
        let root = repo("branch-rename", "[worktrees]\n");
        let (worktrees, session) = harness(&root).await;
        make(&worktrees, session, "").await;
        assert_eq!(
            row(&worktrees, session).await.branch_source,
            BranchSource::Generated
        );

        let detail = worktrees.rename_branch_to(session, "ENG-5").await.unwrap();
        assert_eq!(detail.worktree.branch, "ENG-5");
        let renamed = row(&worktrees, session).await;
        assert_eq!(renamed.branch_source, BranchSource::User);
        assert_eq!(current_branch(&renamed.path), "ENG-5");

        // Another session cannot take a name this one owns.
        let workspace = workspace(&worktrees, session).await;
        let second = another(&worktrees, workspace).await;
        make(&worktrees, second, "ENG-6").await;
        let err = message(
            worktrees
                .rename_branch_to(second, "ENG-5")
                .await
                .unwrap_err(),
        );
        assert!(err.contains("the branch of session"), "{err}");

        // Once it tracks a remote branch, the name is fixed.
        let remote = root.with_file_name("branch-rename-origin.git");
        let _ = std::fs::remove_dir_all(&remote);
        run_git(
            root.parent().unwrap(),
            &["init", "-q", "--bare", remote.to_str().unwrap()],
        );
        run_git(
            &root,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        run_git(
            Path::new(&renamed.path),
            &["push", "-q", "-u", "origin", "ENG-5"],
        );
        let err = message(
            worktrees
                .rename_branch_to(session, "ENG-50")
                .await
                .unwrap_err(),
        );
        assert!(err.contains("has been pushed"), "{err}");
    }
}
