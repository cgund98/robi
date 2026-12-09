//! The `git` calls the harness makes on the user's behalf.
//!
//! Every call goes through [`crate::agent::sandbox::launch::run_command`], so it
//! gets a process group, a timeout, and an output cap for free. The environment
//! is cleared and rebuilt: a repository's `.gitconfig` hooks and aliases are the
//! user's, and the harness only ever runs plumbing and branch commands.
//!
//! The model never needs a `.git` write for any of this. The harness acts as the
//! user, on the user's machine, and only where these functions say.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::agent::sandbox::{floor_file_name, run_command, Request};

/// Longest a single `git` call may take. A worktree add of a large repository is
/// the slowest one, and it copies no objects.
const TIMEOUT: Duration = Duration::from_secs(120);

/// The output cap for one call. Enough for a `git ls-files` listing.
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

/// Run one `git` command in `cwd` and return stdout.
pub async fn run(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let parent_path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned());
    let home = std::env::var("HOME").unwrap_or_default();
    let mut env = vec![
        ("PATH".to_owned(), parent_path),
        ("LANG".to_owned(), "C".to_owned()),
    ];
    if !home.is_empty() {
        env.push(("HOME".to_owned(), home));
    }
    let mut argv = vec!["git".to_owned()];
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    let output = run_command(Request {
        argv,
        cwd: cwd.to_path_buf(),
        env,
        timeout: TIMEOUT,
        output_limit: OUTPUT_LIMIT,
        cancel: CancellationToken::new(),
    })
    .await?;
    if output.exit_code != 0 {
        let stderr = output.stderr.trim();
        return Err(if stderr.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            stderr.to_owned()
        });
    }
    Ok(output.stdout)
}

/// The repository root that contains `workspace`, canonicalised.
pub async fn toplevel(workspace: &Path) -> Result<PathBuf, String> {
    let out = run(workspace, &["rev-parse", "--show-toplevel"]).await?;
    let path = PathBuf::from(out.trim());
    Ok(path.canonicalize().unwrap_or(path))
}

/// Whether `workspace` is the root of a git repository.
///
/// A subdirectory of a repository is refused: `git worktree add` would put the
/// tree outside the directory the sandbox allows, and the user opened a
/// directory, not a checkout.
pub async fn is_repo_root(workspace: &Path) -> bool {
    match toplevel(workspace).await {
        Ok(root) => match workspace.canonicalize() {
            Ok(workspace) => workspace == root,
            Err(_) => false,
        },
        Err(_) => false,
    }
}

/// Whether the repository declares submodules. Those are refused.
pub fn has_submodules(workspace: &Path) -> bool {
    workspace.join(".gitmodules").exists()
}

/// Resolve `base` to a full commit SHA in the main checkout.
pub async fn base_commit(workspace: &Path, base: &str) -> Result<String, String> {
    let spec = format!("{base}^{{commit}}");
    let out = run(workspace, &["rev-parse", "--verify", "--quiet", &spec]).await?;
    let sha = out.trim().to_owned();
    if sha.is_empty() {
        return Err(format!("`{base}` is not a commit in this repository"));
    }
    Ok(sha)
}

/// `git worktree add -b <branch> <path> <commit>`, run in the main checkout.
pub async fn add(workspace: &Path, path: &Path, branch: &str, commit: &str) -> Result<(), String> {
    run(
        workspace,
        &[
            "worktree",
            "add",
            "-b",
            branch,
            &path.to_string_lossy(),
            commit,
        ],
    )
    .await
    .map(|_| ())
}

/// `git worktree add <path> <branch>`, for a branch an earlier attempt made.
pub async fn add_existing(workspace: &Path, path: &Path, branch: &str) -> Result<(), String> {
    run(
        workspace,
        &["worktree", "add", &path.to_string_lossy(), branch],
    )
    .await
    .map(|_| ())
}

/// Whether a local branch of this name exists in the main checkout.
pub async fn branch_exists(workspace: &Path, branch: &str) -> bool {
    let reference = format!("refs/heads/{branch}");
    run(workspace, &["show-ref", "--verify", "--quiet", &reference])
        .await
        .is_ok()
}

/// `git worktree remove [--force] <path>`.
pub async fn remove(workspace: &Path, path: &Path, force: bool) -> Result<(), String> {
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    let path = path.to_string_lossy().into_owned();
    args.push(&path);
    run(workspace, &args).await.map(|_| ())
}

/// Drop records of worktrees whose directories are gone.
pub async fn prune(workspace: &Path) -> Result<(), String> {
    run(workspace, &["worktree", "prune"]).await.map(|_| ())
}

/// Whether the branch has an upstream. A pushed branch keeps its name.
pub async fn has_upstream(worktree: &Path) -> bool {
    run(
        worktree,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .await
    .is_ok()
}

/// `git branch -m <new>`, run inside the worktree.
pub async fn rename_branch(worktree: &Path, new: &str) -> Result<(), String> {
    run(worktree, &["branch", "-m", new]).await.map(|_| ())
}

/// Delete a branch in the main checkout. `Ok(false)` when it was already gone.
pub async fn delete_branch(workspace: &Path, branch: &str) -> Result<bool, String> {
    match run(workspace, &["branch", "-D", branch]).await {
        Ok(_) => Ok(true),
        Err(error) if error.contains("not found") => Ok(false),
        Err(error) => Err(error),
    }
}

/// What a worktree holds beyond its base commit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Paths `git status` reports as changed, staged or not.
    pub uncommitted: usize,
    /// Commits on the branch that the base does not have.
    pub commits: usize,
}

/// Count what the delete confirmation has to name.
pub async fn counts(worktree: &Path, base: &str) -> Result<Counts, String> {
    let status = run(worktree, &["status", "--porcelain"]).await?;
    let uncommitted = status
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count();
    let range = format!("{base}..HEAD");
    let commits = run(worktree, &["rev-list", "--count", &range])
        .await?
        .trim()
        .parse::<usize>()
        .unwrap_or(0);
    Ok(Counts {
        uncommitted,
        commits,
    })
}

/// Tracked files whose name is on the sandbox floor.
///
/// A repository that committed a `.env` has it in every worktree, readable. The
/// harness cannot hide it and does not pretend to: it names it once in the setup
/// log so the user sees it.
pub async fn tracked_floor_files(worktree: &Path) -> Result<Vec<String>, String> {
    let out = run(worktree, &["ls-files", "-z"]).await?;
    let mut found = Vec::new();
    for path in out.split('\0').filter(|path| !path.is_empty()) {
        if floor_file_name(Path::new(path)) {
            found.push(path.to_owned());
        }
    }
    Ok(found)
}

/// The branch checked out in `worktree`, or an error when it is not a checkout.
pub async fn current_branch(worktree: &Path) -> Result<String, String> {
    let out = run(worktree, &["branch", "--show-current"]).await?;
    Ok(out.trim().to_owned())
}

/// Add `/.robi/worktrees/` to the repository's `.git/info/exclude`, once.
///
/// `info/exclude` is untracked, so this never edits a file the user commits.
/// `git status` in the main checkout and ripgrep both read it, which is what
/// keeps the trees out of the root session's searches and diffs.
pub async fn exclude_worktrees(workspace: &Path) -> Result<(), String> {
    let common = run(workspace, &["rev-parse", "--git-common-dir"]).await?;
    let common = PathBuf::from(common.trim());
    let common = if common.is_absolute() {
        common
    } else {
        workspace.join(common)
    };
    let exclude = common.join("info").join("exclude");
    crate::agent::blocking::call(move || add_exclude_line(&exclude, super::paths::EXCLUDE_LINE))
        .await?
}

fn add_exclude_line(exclude: &Path, line: &str) -> Result<(), String> {
    let existing = match std::fs::read_to_string(exclude) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("read {}: {err}", exclude.display())),
    };
    if existing.lines().any(|entry| entry.trim() == line) {
        return Ok(());
    }
    if let Some(parent) = exclude.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("create {}: {err}", parent.display()))?;
    }
    let mut text = existing;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("# robi session worktrees\n");
    text.push_str(line);
    text.push('\n');
    std::fs::write(exclude, text).map_err(|err| format!("write {}: {err}", exclude.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn repo(name: &str) -> PathBuf {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("worktree-git-tests")
            .join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "user.name", "Test"]);
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        std::fs::write(root.join("server.pem"), "key\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "one"]);
        root
    }

    #[tokio::test]
    async fn a_repository_root_is_recognised_and_a_subdirectory_is_not() {
        let root = repo("repo");
        assert!(is_repo_root(&root).await);
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        assert!(!is_repo_root(&nested).await);
        assert!(!is_repo_root(&root.join("absent")).await);
    }

    #[tokio::test]
    async fn a_worktree_is_added_counted_renamed_and_removed() {
        let root = repo("add");
        let base = base_commit(&root, "HEAD").await.unwrap();
        assert_eq!(base.len(), 40);
        let path = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("worktree-git-tests")
            .join("add-wt");
        let _ = std::fs::remove_dir_all(&path);
        add(&root, &path, "robi/0193ab12", &base).await.unwrap();
        assert!(path.join(".git").exists());

        let clean = counts(&path, &base).await.unwrap();
        assert_eq!(
            clean,
            Counts {
                uncommitted: 0,
                commits: 0
            }
        );
        std::fs::write(path.join("a.txt"), "two\n").unwrap();
        assert_eq!(counts(&path, &base).await.unwrap().uncommitted, 1);

        rename_branch(&path, "robi/fix-the-thing-0193ab12")
            .await
            .unwrap();
        assert_eq!(
            git(&path, &["branch", "--show-current"]),
            "robi/fix-the-thing-0193ab12"
        );
        assert!(!has_upstream(&path).await);

        remove(&root, &path, true).await.unwrap();
        assert!(!path.exists());
        assert!(delete_branch(&root, "robi/fix-the-thing-0193ab12")
            .await
            .unwrap());
        prune(&root).await.unwrap();
    }

    #[tokio::test]
    async fn a_committed_floor_file_is_reported() {
        let root = repo("floor");
        let base = base_commit(&root, "HEAD").await.unwrap();
        let path = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("worktree-git-tests")
            .join("floor-wt");
        let _ = std::fs::remove_dir_all(&path);
        add(&root, &path, "robi/0193ab13", &base).await.unwrap();
        assert_eq!(
            tracked_floor_files(&path).await.unwrap(),
            vec!["server.pem"]
        );
        remove(&root, &path, true).await.unwrap();
        delete_branch(&root, "robi/0193ab13").await.unwrap();
    }

    #[tokio::test]
    async fn the_worktree_directory_is_excluded_once() {
        let root = repo("exclude");
        exclude_worktrees(&root).await.unwrap();
        exclude_worktrees(&root).await.unwrap();
        let text = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert_eq!(text.matches(super::super::paths::EXCLUDE_LINE).count(), 1);
        std::fs::create_dir_all(root.join(".robi/worktrees/abc")).unwrap();
        std::fs::write(root.join(".robi/worktrees/abc/x.txt"), "x").unwrap();
        assert_eq!(git(&root, &["status", "--porcelain"]), "");
    }
}
