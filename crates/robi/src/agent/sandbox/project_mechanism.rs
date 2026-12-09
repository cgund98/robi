//! The `mechanism` key of `.robi/sandbox.toml`: a workspace's own sandbox
//! mechanism.
//!
//! The file is written by whoever wrote the repository, and the mechanism decides
//! whether the repository's commands run in a container, a VM, or on the host
//! under Seatbelt or bubblewrap. So, like the `[files]` allow lists, a declared
//! mechanism that differs from the global `sandbox_mechanism` applies only once
//! the user approves it on a `shell` card. The approval names the workspace and
//! the value; an edit to the value asks again. Until it is approved, commands
//! run under the global mechanism, which is the user's own choice.
//!
//! The file is read from the workspace root, never from a session's worktree:
//! the worktree's copy is whatever commit the tree was cut from, and the agent
//! can edit it.
//!
//! Filesystem work: callers run [`load`] on the blocking pool; [`resolve`] does.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::container::config::{Mechanism, PROJECT_FILE};
use super::project_files;
use crate::domain::settings::{keys, store::SettingsStore};

/// The file as this module reads it: only `mechanism`. The other modules own and
/// check the rest.
#[derive(Debug, Default, Deserialize)]
struct ProjectFile {
    mechanism: Option<String>,
}

/// What one call sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceMechanism {
    /// `sandbox_mechanism`.
    pub global: Mechanism,
    /// The file's `mechanism`, when project files are on and it names one.
    pub declared: Option<Mechanism>,
    /// What an approval records for `declared`.
    pub digest: String,
    /// Whether `declared` applies. True when there is nothing to approve: no
    /// declaration, or one equal to the global value.
    pub granted: bool,
    /// Why the file's `mechanism` did not validate. A sandboxed `shell` call
    /// refuses on it.
    pub error: Option<String>,
}

impl WorkspaceMechanism {
    /// Only the global value: project files are off, or the file says nothing.
    pub fn global(global: Mechanism) -> Self {
        Self {
            global,
            declared: None,
            digest: String::new(),
            granted: true,
            error: None,
        }
    }

    /// What commands run under now: the declaration once approved, otherwise
    /// the global setting.
    pub fn effective(&self) -> Mechanism {
        match self.declared {
            Some(declared) if self.granted => declared,
            _ => self.global,
        }
    }

    /// What commands will run under once the workspace's card is answered. A
    /// sandboxed call cannot run while the card is pending, so this is what
    /// the prompt describes.
    pub fn intended(&self) -> Mechanism {
        self.declared.unwrap_or(self.global)
    }

    /// The approval card text, while the declaration waits on the user.
    pub fn pending_reason(&self) -> Option<String> {
        match self.declared {
            Some(declared) if !self.granted => Some(approval_reason(declared, self.global)),
            _ => None,
        }
    }
}

/// The card text for a declaration of `declared` where the user chose `global`.
pub fn approval_reason(declared: Mechanism, global: Mechanism) -> String {
    let consequence = match declared {
        Mechanism::Os => {
            "on this machine under Seatbelt or bubblewrap, outside any container or VM"
        }
        Mechanism::Container => "in a gVisor container",
        Mechanism::MicroVm => "in a microVM with its own Docker daemon",
    };
    format!(
        "This workspace's {PROJECT_FILE} sets mechanism = \"{}\": sandboxed commands would run {consequence}, \
         instead of under your sandbox_mechanism, \"{}\".",
        declared.as_str(),
        global.as_str()
    )
}

/// The stored digest list for approvals. Written by the shell tool when an
/// approved call runs, never through the HTTP API.
pub const GRANTS_KEY: &str = keys::SANDBOX_MECHANISM_GRANTS;

/// Reads `<workspace>/.robi/sandbox.toml`'s `mechanism`.
///
/// `Ok(None)` when the file or the key is absent. An unknown value is an error
/// rather than `os`: a typo in a checked-in file must not quietly pick a
/// mechanism.
pub fn load(workspace: &Path) -> Result<Option<Mechanism>, String> {
    let Ok(text) = std::fs::read_to_string(workspace.join(PROJECT_FILE)) else {
        return Ok(None);
    };
    let file: ProjectFile =
        toml::from_str(&text).map_err(|err| format!("sandbox.toml did not parse: {err}"))?;
    match file.mechanism {
        None => Ok(None),
        Some(value) => Mechanism::parse_strict(&value).map(Some).ok_or_else(|| {
            format!("sandbox.toml: mechanism must be os, container, or microvm, got \"{value}\"")
        }),
    }
}

/// SHA-256 of the canonical workspace and the declared value.
pub fn digest(workspace: &Path, declared: Mechanism) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"mechanism\n");
    hasher.update(workspace.to_string_lossy().as_bytes());
    hasher.update(b"\n");
    hasher.update(declared.as_str().as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The global mechanism, the workspace's declaration, and whether it is approved.
///
/// `project_files_on` is `sandbox_project_files`. Reads the file on every call,
/// so an edit applies to the next command.
pub async fn resolve(
    settings: Option<&dyn SettingsStore>,
    workspace_root: &Path,
    project_files_on: bool,
) -> WorkspaceMechanism {
    let global = super::container::config::mechanism(settings).await;
    if !project_files_on {
        return WorkspaceMechanism::global(global);
    }
    let root = workspace_root.to_path_buf();
    let loaded = crate::agent::blocking::call(move || {
        let canonical: PathBuf = project_files::canonical_root(&root);
        load(&root).map(|declared| (canonical, declared))
    })
    .await;
    let (canonical, declared) = match loaded {
        Ok(Ok((canonical, Some(declared)))) => (canonical, declared),
        Ok(Ok((_, None))) => return WorkspaceMechanism::global(global),
        Ok(Err(error)) | Err(error) => {
            return WorkspaceMechanism {
                error: Some(error),
                ..WorkspaceMechanism::global(global)
            }
        }
    };
    let digest = digest(&canonical, declared);
    let granted = declared == global
        || match settings {
            Some(settings) => project_files::granted(&stored(settings).await, &digest),
            None => false,
        };
    WorkspaceMechanism {
        global,
        declared: Some(declared),
        digest,
        granted,
        error: None,
    }
}

/// Records the user's approval of one declaration.
pub async fn grant(settings: &dyn SettingsStore, digest: &str) -> Result<(), String> {
    let current = stored(settings).await;
    settings
        .set(
            GRANTS_KEY,
            project_files::with_grant(&current, digest),
            false,
        )
        .await
        .map_err(|err| format!("could not record the approval: {err}"))
}

async fn stored(settings: &dyn SettingsStore) -> String {
    settings
        .get(GRANTS_KEY)
        .await
        .ok()
        .flatten()
        .map(|setting| setting.value)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::agent::sandbox::masks::testing::scratch_dir;
    use crate::domain::settings::memory::MemorySettingsStore;

    fn workspace(name: &str, body: Option<&str>) -> PathBuf {
        let root = scratch_dir(name).canonicalize().unwrap();
        if let Some(body) = body {
            std::fs::create_dir_all(root.join(".robi")).unwrap();
            std::fs::write(root.join(PROJECT_FILE), body).unwrap();
        }
        root
    }

    async fn store(global: &str) -> Arc<MemorySettingsStore> {
        let store = Arc::new(MemorySettingsStore::new());
        store
            .set(keys::SANDBOX_MECHANISM, global.to_owned(), false)
            .await
            .unwrap();
        store
    }

    #[test]
    fn the_value_is_parsed_strictly() {
        let root = workspace("mech-load", Some("mechanism = \"microvm\"\n"));
        assert_eq!(load(&root), Ok(Some(Mechanism::MicroVm)));
        std::fs::write(root.join(PROJECT_FILE), "mechanism = \"vm\"\n").unwrap();
        assert!(load(&root).unwrap_err().contains("got \"vm\""));
        std::fs::write(root.join(PROJECT_FILE), "memory_mb = 8192\n").unwrap();
        assert_eq!(load(&root), Ok(None));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(load(&root), Ok(None));
    }

    #[tokio::test]
    async fn project_files_off_means_the_global_value() {
        let root = workspace("mech-off", Some("mechanism = \"os\"\n"));
        let settings = store("microvm").await;
        let resolved = resolve(Some(settings.as_ref()), &root, false).await;
        assert_eq!(resolved, WorkspaceMechanism::global(Mechanism::MicroVm));
        assert_eq!(resolved.effective(), Mechanism::MicroVm);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn a_different_declaration_waits_for_approval_then_applies() {
        let root = workspace("mech-grant", Some("mechanism = \"os\"\n"));
        let settings = store("microvm").await;

        let pending = resolve(Some(settings.as_ref()), &root, true).await;
        assert_eq!(pending.declared, Some(Mechanism::Os));
        assert!(!pending.granted);
        // Until approved, the user's own choice applies.
        assert_eq!(pending.effective(), Mechanism::MicroVm);
        assert_eq!(pending.intended(), Mechanism::Os);
        let reason = pending.pending_reason().unwrap();
        assert!(reason.contains("mechanism = \"os\""), "{reason}");
        assert!(reason.contains("\"microvm\""), "{reason}");

        grant(settings.as_ref(), &pending.digest).await.unwrap();
        let granted = resolve(Some(settings.as_ref()), &root, true).await;
        assert!(granted.granted);
        assert_eq!(granted.effective(), Mechanism::Os);
        assert_eq!(granted.pending_reason(), None);

        // A changed value is a new question.
        std::fs::write(root.join(PROJECT_FILE), "mechanism = \"container\"\n").unwrap();
        let edited = resolve(Some(settings.as_ref()), &root, true).await;
        assert!(!edited.granted);
        assert_eq!(edited.effective(), Mechanism::MicroVm);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn a_declaration_equal_to_the_global_value_needs_no_card() {
        let root = workspace("mech-same", Some("mechanism = \"container\"\n"));
        let settings = store("container").await;
        let resolved = resolve(Some(settings.as_ref()), &root, true).await;
        assert!(resolved.granted);
        assert_eq!(resolved.pending_reason(), None);
        assert_eq!(resolved.effective(), Mechanism::Container);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn an_approval_is_for_one_workspace() {
        let first = workspace("mech-ws-a", Some("mechanism = \"os\"\n"));
        let second = workspace("mech-ws-b", Some("mechanism = \"os\"\n"));
        let settings = store("container").await;
        let pending = resolve(Some(settings.as_ref()), &first, true).await;
        grant(settings.as_ref(), &pending.digest).await.unwrap();
        assert!(resolve(Some(settings.as_ref()), &first, true).await.granted);
        assert!(
            !resolve(Some(settings.as_ref()), &second, true)
                .await
                .granted
        );
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[tokio::test]
    async fn a_bad_value_is_an_error_and_the_global_value_stands() {
        let root = workspace("mech-bad", Some("mechanism = \"firecracker\"\n"));
        let settings = store("container").await;
        let resolved = resolve(Some(settings.as_ref()), &root, true).await;
        assert!(resolved.error.is_some());
        assert_eq!(resolved.effective(), Mechanism::Container);
        let _ = std::fs::remove_dir_all(&root);
    }
}
