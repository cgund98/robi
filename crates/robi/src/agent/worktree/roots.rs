//! The one function that answers "which root does this session work in?".
//!
//! Every per-session reader of `workspace.root` goes through [`session_root`].
//! The workspace root still answers for the files a session shares whatever its
//! worktree: `.robi/sandbox.toml`, `.robi/mcp.json`, `.robi/plans`, and the
//! workspace record itself.

use std::path::{Path, PathBuf};

use crate::domain::chat_session::model::{Worktree, WorktreeState};

/// Where the session's files are.
///
/// A worktree that is being prepared, waiting for setup, failed, or ready is
/// the session root. A removed or merged one is not: its directory is gone, so
/// the session falls back to the workspace root, which is also where a `root`
/// session works.
pub fn session_root(worktree: Option<&Worktree>, workspace_root: &Path) -> PathBuf {
    let Some(worktree) = worktree else {
        return workspace_root.to_path_buf();
    };
    if worktree.path.is_empty() {
        return workspace_root.to_path_buf();
    }
    match worktree.state {
        WorktreeState::Preparing
        | WorktreeState::AwaitingSetup
        | WorktreeState::Ready
        | WorktreeState::SetupFailed => PathBuf::from(&worktree.path),
        WorktreeState::Removed | WorktreeState::Merged | WorktreeState::Root => {
            workspace_root.to_path_buf()
        }
    }
}

/// The paths a session's shell must not read or write because they belong to
/// other sessions.
///
/// A session in the workspace root would otherwise reach every worktree under
/// `<workspace>/.robi/worktrees`. A worktree session's root is its own tree, so
/// the directory is outside its write root already.
pub fn other_session_denies(session_root: &Path, workspace_root: &Path) -> Vec<PathBuf> {
    if session_root == workspace_root {
        vec![super::paths::workspace_dir(workspace_root)]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(state: WorktreeState, path: &str) -> Worktree {
        Worktree {
            path: path.to_owned(),
            branch: "robi/0193ab12".into(),
            base: "0".repeat(40),
            base_ref: "HEAD".into(),
            state,
            setup_phase: None,
            message: None,
            phase_started_at: None,
            merge: None,
        }
    }

    #[test]
    fn no_worktree_is_the_workspace_root() {
        assert_eq!(
            session_root(None, Path::new("/work/app")),
            PathBuf::from("/work/app")
        );
    }

    #[test]
    fn a_live_worktree_is_the_session_root() {
        for state in [
            WorktreeState::Preparing,
            WorktreeState::AwaitingSetup,
            WorktreeState::Ready,
            WorktreeState::SetupFailed,
        ] {
            let tree = worktree(state, "/home/ada/.robi-worktrees/app-1a2b3c4d/5e6f7a8b");
            assert_eq!(
                session_root(Some(&tree), Path::new("/work/app")),
                PathBuf::from("/home/ada/.robi-worktrees/app-1a2b3c4d/5e6f7a8b"),
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_removed_or_root_session_falls_back_to_the_workspace() {
        for state in [WorktreeState::Removed, WorktreeState::Root] {
            let tree = worktree(state, "/gone");
            assert_eq!(
                session_root(Some(&tree), Path::new("/work/app")),
                PathBuf::from("/work/app"),
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_root_session_is_denied_the_worktree_directory() {
        let root = Path::new("/work/app");
        assert_eq!(
            other_session_denies(root, root),
            vec![PathBuf::from("/work/app/.robi/worktrees")]
        );
        assert!(other_session_denies(Path::new("/work/app/.robi/worktrees/a"), root).is_empty());
    }
}
