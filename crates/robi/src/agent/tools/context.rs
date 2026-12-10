//! Per-session inputs the tools share.

use std::path::PathBuf;
use std::sync::Arc;

use robi_core::error::ToolError;
use robi_core::ids::SessionId;

use crate::agent::sandbox::project_files;
use crate::agent::workspace::{resolve_path, user_home, PathFilter, ResolvedPath};
use crate::domain::chat_session::service::ChatSessionService;
use crate::domain::settings::store::SettingsStore;

/// The workspace and the session whose path rules a tool call reloads.
pub struct ToolContext {
    pub session_id: SessionId,
    /// The session's root: its worktree when it has one, else the workspace root.
    /// Every tool call resolves relative paths against this.
    pub root: PathBuf,
    /// The workspace root. It still answers for the files a session shares with
    /// every other session whatever its worktree: `.robi/plans`, the `[files]`
    /// table, and the workspace record.
    pub workspace_root: PathBuf,
    pub sessions: Arc<ChatSessionService>,
    /// Capped shell streams. Absent in tests that do not compress.
    pub originals: Option<Arc<dyn crate::agent::compress::OriginalStore>>,
    /// Live settings. Each path-filter and sandbox build reads
    /// `path_allow_read` and `path_allow_write` from here. Absent in tests.
    pub settings: Option<Arc<dyn SettingsStore>>,
}

impl ToolContext {
    pub async fn filter(&self) -> Result<PathFilter, ToolError> {
        let session = self
            .sessions
            .get_chat_session(self.session_id)
            .await
            .map_err(|err| ToolError::Failed(err.to_string()))?;
        let mut rules = session.path_rules;
        for skill in self.skills() {
            if skill.directory.as_os_str().is_empty() {
                continue;
            }
            let relative =
                crate::agent::workspace::workspace_relative(&self.root, &skill.directory);
            rules
                .allow_read
                .push(crate::agent::skills::read_allow(&relative));
        }
        self.append_configured_allows(&mut rules).await;
        PathFilter::for_session(&rules, !self.in_worktree()).map_err(ToolError::Failed)
    }

    /// Whether the session runs in its own worktree rather than the workspace
    /// root. Such a session sees every file in its tree: the secret-file floor
    /// is not applied inside it.
    pub fn in_worktree(&self) -> bool {
        self.root != self.workspace_root
    }

    /// Settings paths, with `~/` expanded, appended to the session allow lists.
    ///
    /// Reads the store on this call. A write that landed after this agent was
    /// built is included.
    pub async fn append_configured_allows(
        &self,
        rules: &mut crate::domain::chat_session::model::PathRules,
    ) {
        let Some(settings) = &self.settings else {
            return;
        };
        let Ok(home) = user_home() else {
            return;
        };
        let read = setting_text(settings, crate::domain::settings::keys::PATH_ALLOW_READ).await;
        let write = setting_text(settings, crate::domain::settings::keys::PATH_ALLOW_WRITE).await;
        let entries = setting_text(settings, crate::domain::settings::keys::PATH_ENTRIES).await;
        rules
            .allow_read
            .extend(super::grant::allows_from_setting(&self.root, &home, &read));
        rules.allow_read.extend(super::grant::allows_from_setting(
            &self.root, &home, &entries,
        ));
        rules
            .allow_write
            .extend(super::grant::allows_from_setting(&self.root, &home, &write));
        // The workspace's `[files]` table. `hide` applies once project files are
        // on; the allow lists also need the user's approval of this exact list.
        let files = self.workspace_files().await;
        if let Some(error) = &files.error {
            tracing::warn!(%error, "ignoring the workspace [files] table");
        }
        if let Some(resolved) = &files.resolved {
            for entry in &resolved.hide {
                rules.deny_read.push(entry.pattern());
                rules.deny_write.push(entry.pattern());
            }
            if files.granted {
                rules
                    .allow_read
                    .extend(resolved.allow_read.iter().map(|entry| entry.pattern()));
                rules
                    .allow_write
                    .extend(resolved.allow_write.iter().map(|entry| entry.pattern()));
            }
        }
    }

    /// The workspace's `[files]` table and whether its allow lists are approved.
    ///
    /// Empty unless `sandbox_project_files` is on. Reads the file on every call,
    /// so an edit applies to the next command.
    pub async fn workspace_files(&self) -> WorkspaceFiles {
        use crate::domain::settings::keys;
        if self.setting_value(keys::SANDBOX_PROJECT_FILES).await != keys::PROJECT_FILES_ON {
            return WorkspaceFiles::default();
        }
        let root = self.root.clone();
        let loaded = crate::agent::blocking::call(move || {
            let canonical = project_files::canonical_root(&root);
            project_files::load(&root).map(|resolved| (canonical, resolved))
        })
        .await;
        let (canonical, resolved) = match loaded {
            Ok(Ok((canonical, Some(resolved)))) => (canonical, resolved),
            Ok(Ok((_, None))) => return WorkspaceFiles::default(),
            Ok(Err(error)) => {
                return WorkspaceFiles {
                    error: Some(error.to_string()),
                    ..WorkspaceFiles::default()
                }
            }
            Err(error) => {
                return WorkspaceFiles {
                    error: Some(error),
                    ..WorkspaceFiles::default()
                }
            }
        };
        let digest = resolved.digest(&canonical);
        let granted = !resolved.opens_files()
            || project_files::granted(
                &self.setting_value(keys::SANDBOX_FILE_GRANTS).await,
                &digest,
            );
        WorkspaceFiles {
            resolved: Some(resolved),
            digest,
            granted,
            error: None,
        }
    }

    /// The workspace's `mechanism` declaration and whether it is approved.
    ///
    /// Read from the workspace root, not the session's worktree, like the rest
    /// of the sandbox settings. Only the global value unless
    /// `sandbox_project_files` is on.
    pub async fn workspace_mechanism(
        &self,
    ) -> crate::agent::sandbox::project_mechanism::WorkspaceMechanism {
        use crate::domain::settings::keys;
        let project_files_on =
            self.setting_value(keys::SANDBOX_PROJECT_FILES).await == keys::PROJECT_FILES_ON;
        crate::agent::sandbox::project_mechanism::resolve(
            self.settings.as_deref(),
            &self.workspace_root,
            project_files_on,
        )
        .await
    }

    /// The mechanism this session runs. Stored if it has one, otherwise the
    /// workspace's view, which is what the card and the first call use.
    ///
    /// A missing row falls back to the workspace view: it is the behaviour a
    /// session had before the value was stored, and it cannot widen anything a
    /// `Pending` session would not already run under.
    pub async fn session_mechanism(
        &self,
    ) -> crate::agent::sandbox::session_mechanism::SessionMechanism {
        use crate::agent::sandbox::session_mechanism::SessionMechanism;
        let stored = match self.sessions.get_chat_session(self.session_id).await {
            Ok(chat) => chat.sandbox.mechanism,
            Err(_) => None,
        };
        match stored {
            Some(mechanism) => SessionMechanism::Stored(mechanism),
            None => SessionMechanism::Pending(self.workspace_mechanism().await),
        }
    }

    /// Store `mechanism` for this session, and return what the row holds.
    ///
    /// A compare-and-set, so the answer is the session's value even when a
    /// second call stored one first.
    pub async fn store_session_mechanism(
        &self,
        mechanism: crate::domain::settings::Mechanism,
    ) -> Result<crate::domain::settings::Mechanism, ToolError> {
        self.sessions
            .store_sandbox_mechanism(self.session_id, mechanism)
            .await
            .map_err(|err| ToolError::Failed(format!("could not store the sandbox: {err}")))
    }

    /// Records the user's approval of one workspace `mechanism`.
    pub async fn grant_workspace_mechanism(&self, digest: &str) -> Result<(), ToolError> {
        let Some(settings) = &self.settings else {
            return Ok(());
        };
        crate::agent::sandbox::project_mechanism::grant(settings.as_ref(), digest)
            .await
            .map_err(ToolError::Failed)
    }

    /// Records the user's approval of one `[files]` allow list.
    pub async fn grant_workspace_files(&self, digest: &str) -> Result<(), ToolError> {
        use crate::domain::settings::keys;
        let Some(settings) = &self.settings else {
            return Ok(());
        };
        let stored = setting_text(settings, keys::SANDBOX_FILE_GRANTS).await;
        settings
            .set(
                keys::SANDBOX_FILE_GRANTS,
                project_files::with_grant(&stored, digest),
                false,
            )
            .await
            .map_err(|err| ToolError::Failed(format!("could not record the approval: {err}")))
    }

    /// Skills for this workspace, including home and the bundled creator.
    pub fn skills(&self) -> Vec<crate::agent::skills::Skill> {
        crate::agent::skills::scan(super::skill::skill_home().as_deref(), Some(&self.root))
    }

    pub fn resolve(&self, argument: &str) -> Result<ResolvedPath, ToolError> {
        let home = user_home().map_err(|err| ToolError::Failed(err.to_string()))?;
        resolve_path(&self.root, argument, &home)
            .map_err(|err| ToolError::Failed(format!("{err}: {argument}")))
    }

    /// The stored string for `key`, or empty when it is absent or the read fails.
    /// A stored whole number from 1 through `max`. Absent or unusable is `default`.
    pub async fn bounded_u32(&self, key: &str, default: u32, max: u32) -> u32 {
        let raw = self.setting_value(key).await;
        let value = if raw.is_empty() {
            None
        } else {
            Some(raw.as_str())
        };
        crate::domain::settings::keys::parse_bounded(value, default, max)
    }

    pub async fn setting_value(&self, key: &str) -> String {
        let Some(settings) = &self.settings else {
            return String::new();
        };
        setting_text(settings, key).await
    }
}

/// A workspace's `[files]` table as one tool call sees it.
#[derive(Debug, Default, Clone)]
pub struct WorkspaceFiles {
    /// The validated table. `None` when project files are off, the file is
    /// absent, or it did not validate.
    pub resolved: Option<project_files::Resolved>,
    /// What an approval records for this list.
    pub digest: String,
    /// Whether the allow lists apply. True when there are none to approve.
    pub granted: bool,
    /// Why the table did not validate. A sandboxed `shell` call refuses on it.
    pub error: Option<String>,
}

impl WorkspaceFiles {
    /// The approval card text, when the allow lists wait on the user.
    pub fn pending_reason(&self) -> Option<String> {
        match &self.resolved {
            Some(resolved) if !self.granted => Some(resolved.approval_reason()),
            _ => None,
        }
    }
}

pub fn display_path(path: &ResolvedPath) -> String {
    if path.relative.is_empty() {
        ".".to_owned()
    } else {
        path.relative.clone()
    }
}

async fn setting_text(settings: &Arc<dyn SettingsStore>, key: &str) -> String {
    match settings.get(key).await {
        Ok(Some(setting)) => setting.value,
        Ok(None) => String::new(),
        Err(err) => {
            tracing::error!(%key, %err, "failed to read a path allow setting");
            String::new()
        }
    }
}
