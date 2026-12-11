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
/// A worktree that is being prepared, waiting for setup, failed, ready, or
/// still being removed is the session root. A removed or merged one is not: its directory is gone, so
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
        | WorktreeState::SetupFailed
        | WorktreeState::Removing => PathBuf::from(&worktree.path),
        WorktreeState::Removed | WorktreeState::Merged | WorktreeState::Root => {
            workspace_root.to_path_buf()
        }
    }
}

/// [`session_root`], or the workspace root when the worktree's directory is
/// gone from disk.
///
/// For opening a path in an editor or linking one in a reply: a merged or
/// removed tree already falls back, and so does one deleted by hand, so a click
/// lands on the host's copy instead of failing. Blocking: one `stat`.
pub fn existing_session_root(worktree: Option<&Worktree>, workspace_root: &Path) -> PathBuf {
    let root = session_root(worktree, workspace_root);
    if root != workspace_root && !root.is_dir() {
        return workspace_root.to_path_buf();
    }
    root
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
            branch_source: Default::default(),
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
    fn a_tree_missing_from_disk_opens_in_the_workspace() {
        let workspace = std::env::temp_dir();
        let gone = worktree(WorktreeState::Ready, "/robi-test/no/such/tree");
        assert_eq!(existing_session_root(Some(&gone), &workspace), workspace);
        let merged = worktree(WorktreeState::Merged, "/robi-test/no/such/tree");
        assert_eq!(existing_session_root(Some(&merged), &workspace), workspace);
        let here = worktree(WorktreeState::Ready, &workspace.display().to_string());
        let other = workspace.join("robi-no-such-workspace");
        assert_eq!(existing_session_root(Some(&here), &other), workspace);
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
