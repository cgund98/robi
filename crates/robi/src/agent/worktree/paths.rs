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

/// The first eight hex characters of an id.
///
/// The same slice the terminal's tool cards use, so a short id looks the same
/// everywhere a person reads one.
pub fn short_id(id: impl std::fmt::Display) -> String {
    let hex: String = id.to_string().chars().filter(|ch| *ch != '-').collect();
    if hex.len() >= 8 {
        hex[..8].to_owned()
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

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn a_short_id_is_eight_hex_characters() {
        let id =
            SessionId::from_uuid(Uuid::parse_str("0193ab12-3456-7890-abcd-ef0123456789").unwrap());
        assert_eq!(short_id(id), "0193ab12");
    }

    #[test]
    fn the_path_is_under_the_workspace_robi_directory() {
        let session =
            SessionId::from_uuid(Uuid::parse_str("0193ab12-3456-7890-abcd-ef0123456789").unwrap());
        assert_eq!(
            worktree_path(Path::new("/work/app"), session),
            PathBuf::from("/work/app/.robi/worktrees/0193ab12")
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
