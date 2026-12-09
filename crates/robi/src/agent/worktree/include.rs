//! Copying ignored or untracked files into a new worktree.
//!
//! A worktree starts with tracked files only, which is the point: it holds
//! nothing the user did not decide to put there. `include` names the exceptions,
//! as literal paths relative to the workspace root. Each is copied before any
//! setup runs, so a setup step can rewrite one it needs to adjust.
//!
//! The copy uses `std::fs::copy`. On APFS a same-volume copy is copy-on-write, so
//! a large `target/` costs nothing until something changes it; elsewhere it is a
//! plain copy, which is why the docs say a setup's `cp -c` may do nothing.
//!
//! Filesystem work: callers run [`copy_all`] on the blocking pool.

use std::path::Path;

/// Copy every entry from `workspace` into `worktree`.
///
/// An entry that does not exist is skipped: the table may name a file that only
/// some checkouts have. Returns the entries actually copied, in table order.
pub fn copy_all(
    workspace: &Path,
    worktree: &Path,
    entries: &[String],
) -> Result<Vec<String>, String> {
    let mut copied = Vec::new();
    for entry in entries {
        let source = workspace.join(entry);
        if !source.exists() {
            continue;
        }
        let target = worktree.join(entry);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("create {}: {err}", parent.display()))?;
        }
        copy_path(&source, &target)?;
        copied.push(entry.clone());
    }
    Ok(copied)
}

fn copy_path(source: &Path, target: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(source)
        .map_err(|err| format!("read {}: {err}", source.display()))?;
    if meta.is_dir() {
        std::fs::create_dir_all(target)
            .map_err(|err| format!("create {}: {err}", target.display()))?;
        let entries =
            std::fs::read_dir(source).map_err(|err| format!("list {}: {err}", source.display()))?;
        for entry in entries {
            let entry = entry.map_err(|err| format!("list {}: {err}", source.display()))?;
            copy_path(&entry.path(), &target.join(entry.file_name()))?;
        }
        return Ok(());
    }
    std::fs::copy(source, target)
        .map(|_| ())
        .map_err(|err| format!("copy {}: {err}", source.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("worktree-include-tests")
            .join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn a_missing_entry_is_skipped_and_a_tree_is_copied() {
        let root = scratch("copy");
        let workspace = root.join("workspace");
        let worktree = root.join("worktree");
        std::fs::create_dir_all(workspace.join("config")).unwrap();
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(workspace.join("config/dev.toml"), "a = 1\n").unwrap();
        std::fs::write(workspace.join(".env"), "SECRET=1\n").unwrap();

        let copied = copy_all(
            &workspace,
            &worktree,
            &[
                "config".to_owned(),
                "absent.txt".to_owned(),
                ".env".to_owned(),
            ],
        )
        .unwrap();
        assert_eq!(copied, vec!["config", ".env"]);
        assert_eq!(
            std::fs::read_to_string(worktree.join("config/dev.toml")).unwrap(),
            "a = 1\n"
        );
        assert_eq!(
            std::fs::read_to_string(worktree.join(".env")).unwrap(),
            "SECRET=1\n"
        );
    }
}
