//! Where a session's worktree lives on disk.
//!
//! `<workspace>/.robi/worktrees/<short session id>`, beside the workspace's
//! other robi files. Three things keep a tree there out of the way:
//!
//! - the harness adds `/.robi/worktrees/` to the repository's
//!   `.git/info/exclude`, which is untracked, so `git status` in the main
//!   checkout and every ripgrep search skip the trees;
//! - a session that works in the workspace root gets a read and write deny on
//!   the directory, so it cannot open another session's tree;
//! - the marker and the setup log sit beside each tree, not inside it, so
//!   neither shows in the tree's own `git status`.
//!
//! A row stores the absolute path it was given, so a tree made under an older
//! location keeps working and is removed from where it is.

use std::path::{Path, PathBuf};

use robi_core::ids::SessionId;

/// The directory, relative to the workspace root, that holds its worktrees.
pub const WORKTREES_DIR: &str = ".robi/worktrees";

/// The line the harness adds to `.git/info/exclude`.
pub const EXCLUDE_LINE: &str = "/.robi/worktrees/";

/// The last eight hex characters of an id.
///
/// Ids are UUIDv7, whose leading characters are a millisecond timestamp: the
/// first eight change only every 65 seconds, so two sessions made in the same
/// minute shared a worktree directory. The tail is random.
///
/// The same slice the terminal's tool cards and the web UI use, so a short id
/// looks the same everywhere a person reads one.
pub fn short_id(id: impl std::fmt::Display) -> String {
    let hex: String = id.to_string().chars().filter(|ch| *ch != '-').collect();
    if hex.len() >= 8 {
        hex[hex.len() - 8..].to_owned()
    } else {
        hex
    }
}

/// `<workspace>/.robi/worktrees/<short session id>`
pub fn worktree_path(workspace_root: &Path, session: SessionId) -> PathBuf {
    workspace_dir(workspace_root).join(short_id(session))
}

/// `<workspace>/.robi/worktrees`, the directory every tree of a workspace is in.
pub fn workspace_dir(workspace_root: &Path) -> PathBuf {
    workspace_root.join(WORKTREES_DIR)
}

/// The workspace root a session root belongs to: the main checkout for a tree
/// at `<workspace>/.robi/worktrees/<id>`, and the root itself otherwise. Path
/// logic only; a tree made under an older location maps to itself.
pub fn workspace_root_of(session_root: &Path) -> PathBuf {
    session_root
        .parent()
        .filter(|parent| parent.ends_with(WORKTREES_DIR))
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map_or_else(|| session_root.to_path_buf(), Path::to_path_buf)
}

/// The setup log beside a worktree: `<worktree>.log`.
///
/// Every setup command and its full output, appended. Beside the tree for the
/// same reason as the marker.
pub fn log_path(worktree: &Path) -> PathBuf {
    let mut name = worktree.as_os_str().to_owned();
    name.push(".log");
    PathBuf::from(name)
}

/// The marker beside a worktree: `<worktree>.json`.
///
/// Beside, not inside: a file in the tree would show in `git status` and in the
/// agent's diff. It records what the startup sweep needs once the session row
/// is gone, chiefly whether the host setup ran.
pub fn marker_path(worktree: &Path) -> PathBuf {
    let mut name = worktree.as_os_str().to_owned();
    name.push(".json");
    PathBuf::from(name)
}

/// The ref that holds a removed tree's uncommitted work until the tree is
/// made again. Outside `refs/heads`, so it never shows in `git branch`, and
/// `gc` keeps what it points at.
pub fn snapshot_ref(session: SessionId) -> String {
    format!("refs/robi/snapshots/{session}")
}

/// The branch tip before the last squash or amend, kept so **Undo squash**
/// can put it back. Outside `refs/heads` like the snapshot.
pub fn undo_before_ref(session: SessionId) -> String {
    format!("refs/robi/undo/{session}/before")
}

/// The branch tip the last squash or amend made. Undo is offered only while
/// the branch is still there.
pub fn undo_after_ref(session: SessionId) -> String {
    format!("refs/robi/undo/{session}/after")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_maps_to_its_workspace_and_a_root_to_itself() {
        let root = Path::new("/repo/app");
        let tree = worktree_path(root, SessionId::new());
        assert_eq!(workspace_root_of(&tree), root);
        assert_eq!(workspace_root_of(root), root);
        assert_eq!(workspace_root_of(Path::new("/")), Path::new("/"));
    }
    use uuid::Uuid;

    #[test]
    fn a_short_id_is_the_last_eight_hex_characters() {
        let id =
            SessionId::from_uuid(Uuid::parse_str("0193ab12-3456-7890-abcd-ef0123456789").unwrap());
        assert_eq!(short_id(id), "23456789");
    }

    #[test]
    fn sessions_made_in_the_same_minute_get_separate_trees() {
        let first =
            SessionId::from_uuid(Uuid::parse_str("01a25ced-07d3-7752-95b0-77f2c825b0ed").unwrap());
        let second =
            SessionId::from_uuid(Uuid::parse_str("01a25ced-9a44-7097-ba25-95a62fcd0a75").unwrap());
        let root = Path::new("/work/app");
        assert_ne!(worktree_path(root, first), worktree_path(root, second));
    }

    #[test]
    fn the_path_is_under_the_workspace_robi_directory() {
        let session =
            SessionId::from_uuid(Uuid::parse_str("0193ab12-3456-7890-abcd-ef0123456789").unwrap());
        assert_eq!(
            worktree_path(Path::new("/work/app"), session),
            PathBuf::from("/work/app/.robi/worktrees/23456789")
        );
    }

    #[test]
    fn the_log_sits_beside_the_worktree() {
        assert_eq!(
            log_path(Path::new("/work/app/.robi/worktrees/0193ab12")),
            PathBuf::from("/work/app/.robi/worktrees/0193ab12.log")
        );
    }

    #[test]
    fn the_marker_sits_beside_the_worktree() {
        assert_eq!(
            marker_path(Path::new("/work/app/.robi/worktrees/0193ab12")),
            PathBuf::from("/work/app/.robi/worktrees/0193ab12.json")
        );
    }
}
