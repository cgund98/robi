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

use crate::agent::sandbox::{floor_file_name, run_command, CommandOutput, Request};

/// Longest a single `git` call may take. A worktree add of a large repository is
/// the slowest one, and it copies no objects.
const TIMEOUT: Duration = Duration::from_secs(120);

/// The output cap for one call. Enough for a `git ls-files` listing.
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

/// Run one `git` command in `cwd` and return stdout.
pub async fn run(cwd: &Path, args: &[&str]) -> Result<String, String> {
    run_env(cwd, args, &[]).await
}

/// [`run`], with extra environment variables, for a temporary index or a
/// commit identity.
pub async fn run_env(cwd: &Path, args: &[&str], extra: &[(&str, &str)]) -> Result<String, String> {
    let output = run_raw(cwd, args, extra).await?;
    if output.exit_code != 0 {
        return Err(failure(args, &output));
    }
    Ok(output.stdout)
}

/// Run `git` and return the output whatever the exit code, for the commands
/// whose exit code is an answer (`merge-tree`, `merge-base --is-ancestor`).
pub async fn run_raw(
    cwd: &Path,
    args: &[&str],
    extra: &[(&str, &str)],
) -> Result<CommandOutput, String> {
    run_raw_within(cwd, args, extra, TIMEOUT).await
}

/// [`run_raw`] with its own time limit, for a commit that runs the
/// repository's hooks.
pub async fn run_raw_within(
    cwd: &Path,
    args: &[&str],
    extra: &[(&str, &str)],
    timeout: Duration,
) -> Result<CommandOutput, String> {
    let parent_path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned());
    let home = std::env::var("HOME").unwrap_or_default();
    let mut env = vec![
        ("PATH".to_owned(), parent_path),
        ("LANG".to_owned(), "C".to_owned()),
        // Nothing the harness runs may stop for an editor or a prompt.
        ("GIT_EDITOR".to_owned(), "true".to_owned()),
        ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
    ];
    if !home.is_empty() {
        env.push(("HOME".to_owned(), home));
    }
    env.extend(
        extra
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
    );
    let mut argv = vec!["git".to_owned()];
    argv.extend(args.iter().map(|arg| (*arg).to_owned()));
    run_command(Request {
        argv,
        cwd: cwd.to_path_buf(),
        env,
        timeout,
        output_limit: OUTPUT_LIMIT,
        cancel: CancellationToken::new(),
        tap: Default::default(),
    })
    .await
}

fn failure(args: &[&str], output: &CommandOutput) -> String {
    let stderr = output.stderr.trim();
    if !stderr.is_empty() {
        return stderr.to_owned();
    }
    let stdout = output.stdout.trim();
    if !stdout.is_empty() {
        return stdout.to_owned();
    }
    format!("git {} failed", args.join(" "))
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

/// `git worktree add --track -b <branch> <path> <remote ref>`: a local branch
/// that tracks a branch only the remote has.
pub async fn add_tracking(
    workspace: &Path,
    path: &Path,
    branch: &str,
    remote_ref: &str,
) -> Result<(), String> {
    run(
        workspace,
        &[
            "worktree",
            "add",
            "--track",
            "-b",
            branch,
            &path.to_string_lossy(),
            remote_ref,
        ],
    )
    .await
    .map(|_| ())
}

/// The remote-tracking branch for `branch`, as `<remote>/<branch>`, when a
/// remote has one. `origin` wins when several do; otherwise the first by name.
pub async fn remote_branch(workspace: &Path, branch: &str) -> Option<String> {
    let out = run(
        workspace,
        &["for-each-ref", "--format=%(refname:short)", "refs/remotes/"],
    )
    .await
    .ok()?;
    let suffix = format!("/{branch}");
    let mut found: Vec<&str> = out
        .lines()
        .filter(|name| name.ends_with(&suffix) && name.len() > suffix.len())
        // `origin/feature/x` ends with `/x` too; the remote part has no `/`.
        .filter(|name| !name[..name.len() - suffix.len()].contains('/'))
        .collect();
    found.sort_unstable();
    found
        .iter()
        .find(|name| name.starts_with("origin/"))
        .or_else(|| found.first())
        .map(|name| (*name).to_owned())
}

/// `git merge-base <a> <b>`, or `None` when they share no history.
pub async fn merge_base(cwd: &Path, a: &str, b: &str) -> Option<String> {
    let out = run(cwd, &["merge-base", a, b]).await.ok()?;
    let sha = out.trim();
    (!sha.is_empty()).then(|| sha.to_owned())
}

/// Whether `name` is a name `git branch` would accept.
pub async fn valid_branch_name(cwd: &Path, name: &str) -> bool {
    !name.starts_with('-')
        && run(cwd, &["check-ref-format", "--branch", name])
            .await
            .is_ok()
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

/// Take a worktree off disk, however much of it is left.
///
/// `git worktree remove --force` first. It refuses a directory an earlier,
/// interrupted removal left half deleted, so a directory under
/// `.robi/worktrees` is then deleted outright and git's record pruned. A tree
/// the user locked is left alone.
pub async fn force_remove_tree(workspace: &Path, path: &Path) -> Result<(), String> {
    let Err(refused) = remove(workspace, path, true).await else {
        return Ok(());
    };
    let managed = crate::agent::worktree::paths::workspace_dir(workspace);
    let managed = managed.canonicalize().unwrap_or(managed);
    let inside = path
        .canonicalize()
        .is_ok_and(|path| path != managed && path.starts_with(&managed));
    if refused.contains("locked") || (path.exists() && !inside) {
        return Err(refused);
    }
    if path.exists() {
        tracing::warn!(err = %refused, path = %path.display(), "git worktree remove failed; deleting the directory");
        let target = path.to_path_buf();
        crate::agent::blocking::call(move || std::fs::remove_dir_all(&target))
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| format!("could not delete {}: {err}", path.display()))?;
    }
    prune(workspace).await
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

/// Tracked files whose name is on the sandbox floor, or that one of the user's
/// `hide` patterns names.
///
/// A repository that committed a `.env` has it in every worktree, readable. The
/// harness cannot hide it and does not pretend to: it names it once in the setup
/// log so the user sees it.
pub async fn tracked_floor_files(
    worktree: &Path,
    hide: &[crate::domain::settings::hide::HidePattern],
) -> Result<Vec<String>, String> {
    let out = run(worktree, &["ls-files", "-z"]).await?;
    let matcher = crate::agent::sandbox::HideMatcher::new(hide.iter());
    let mut found = Vec::new();
    for path in out.split('\0').filter(|path| !path.is_empty()) {
        if floor_file_name(Path::new(path)) || matcher.matches(Path::new(path), worktree) {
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

/// The identity on commits only robi makes and nobody pushes: snapshots.
const ROBI_IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "robi"),
    ("GIT_AUTHOR_EMAIL", "robi@localhost"),
    ("GIT_COMMITTER_NAME", "robi"),
    ("GIT_COMMITTER_EMAIL", "robi@localhost"),
];

/// The oldest git with `merge-tree --write-tree`, which the merge preview needs.
pub const MERGE_MIN_VERSION: (u32, u32) = (2, 38);

/// `git --version` as `(major, minor)` and the text it printed.
pub async fn version(cwd: &Path) -> Result<((u32, u32), String), String> {
    let out = run(cwd, &["--version"]).await?;
    let text = out.trim().to_owned();
    let number = text
        .split_whitespace()
        .find(|word| word.chars().next().is_some_and(|ch| ch.is_ascii_digit()))
        .ok_or_else(|| format!("could not read the git version from `{text}`"))?;
    let mut parts = number.split('.');
    let major = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|part| part.parse().ok()).unwrap_or(0);
    Ok(((major, minor), number.to_owned()))
}

/// Resolve any revision to a full commit SHA, or `None` when it names none.
pub async fn rev_parse(cwd: &Path, spec: &str) -> Option<String> {
    let spec = format!("{spec}^{{commit}}");
    run(cwd, &["rev-parse", "--verify", "--quiet", &spec])
        .await
        .ok()
        .map(|out| out.trim().to_owned())
        .filter(|sha| !sha.is_empty())
}

/// Whether `ancestor` is reachable from `descendant`.
pub async fn is_ancestor(cwd: &Path, ancestor: &str, descendant: &str) -> bool {
    run_raw(
        cwd,
        &["merge-base", "--is-ancestor", ancestor, descendant],
        &[],
    )
    .await
    .is_ok_and(|output| output.exit_code == 0)
}

/// Whether `path` is the top of a git worktree, checked with `git`.
pub async fn is_worktree(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }
    match toplevel(path).await {
        Ok(top) => path.canonicalize().is_ok_and(|path| path == top),
        Err(_) => false,
    }
}

/// The branch the main checkout has checked out, or `None` when `HEAD` is
/// detached.
pub async fn host_branch(workspace: &Path) -> Option<String> {
    run(workspace, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .await
        .ok()
        .map(|out| out.trim().to_owned())
        .filter(|branch| !branch.is_empty())
}

/// Commits `target` has that `branch` does not.
pub async fn behind(workspace: &Path, branch: &str, target: &str) -> Option<usize> {
    let range = format!("{branch}..{target}");
    run(workspace, &["rev-list", "--count", &range])
        .await
        .ok()
        .and_then(|out| out.trim().parse().ok())
}

/// Commits on `branch` beyond `base`, read in the main checkout, for a session
/// whose tree is off disk.
pub async fn branch_commits(workspace: &Path, base: &str, branch: &str) -> Option<usize> {
    let range = format!("{base}..{branch}");
    run(workspace, &["rev-list", "--count", &range])
        .await
        .ok()
        .and_then(|out| out.trim().parse().ok())
}

/// The tree's own git directory: `.git/worktrees/<name>` for a linked tree.
pub async fn git_dir(worktree: &Path) -> Result<PathBuf, String> {
    let out = run(worktree, &["rev-parse", "--absolute-git-dir"]).await?;
    Ok(PathBuf::from(out.trim()))
}

/// What git is in the middle of in a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InProgress {
    Merge,
    /// A rebase, at commit `step` of `total` when git says.
    Rebase {
        step: usize,
        total: usize,
    },
    CherryPick,
}

/// Whether a merge, rebase, or cherry-pick is unfinished in `worktree`.
pub async fn in_progress(worktree: &Path) -> Option<InProgress> {
    let dir = git_dir(worktree).await.ok()?;
    crate::agent::blocking::call(move || in_progress_at(&dir))
        .await
        .ok()
        .flatten()
}

fn in_progress_at(dir: &Path) -> Option<InProgress> {
    for name in ["rebase-merge", "rebase-apply"] {
        let rebase = dir.join(name);
        if rebase.is_dir() {
            let read = |file: &str| {
                std::fs::read_to_string(rebase.join(file))
                    .ok()
                    .and_then(|text| text.trim().parse::<usize>().ok())
                    .unwrap_or(0)
            };
            let (step, total) = if name == "rebase-merge" {
                (read("msgnum"), read("end"))
            } else {
                (read("next"), read("last"))
            };
            return Some(InProgress::Rebase { step, total });
        }
    }
    if dir.join("MERGE_HEAD").exists() {
        return Some(InProgress::Merge);
    }
    if dir.join("CHERRY_PICK_HEAD").exists() {
        return Some(InProgress::CherryPick);
    }
    None
}

/// When the tree last saw a commit, a checkout, or a `git add`: the newest of
/// the mtimes of its `index` and `logs/HEAD`. Two `stat` calls, no `git`.
///
/// The tree's `.git` is a file naming its git directory, which is read rather
/// than asked of `git`, so a pass over every tree stays cheap.
pub fn last_activity(worktree: &Path) -> Option<std::time::SystemTime> {
    let dot_git = worktree.join(".git");
    let dir = if dot_git.is_dir() {
        dot_git
    } else {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let line = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?;
        let dir = PathBuf::from(line.trim());
        if dir.is_absolute() {
            dir
        } else {
            worktree.join(dir)
        }
    };
    ["index", "logs/HEAD"]
        .iter()
        .filter_map(|name| std::fs::metadata(dir.join(name)).ok())
        .filter_map(|meta| meta.modified().ok())
        .max()
}

/// One entry of `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedWorktree {
    pub path: PathBuf,
    /// The branch checked out there, without `refs/heads/`. `None` when
    /// detached or bare.
    pub branch: Option<String>,
    /// Git marks the entry prunable: its directory is gone.
    pub prunable: bool,
}

/// Every worktree git knows for the repository, the main checkout first.
pub async fn worktree_list(workspace: &Path) -> Result<Vec<ListedWorktree>, String> {
    let out = run(workspace, &["worktree", "list", "--porcelain"]).await?;
    Ok(parse_worktree_list(&out))
}

fn parse_worktree_list(out: &str) -> Vec<ListedWorktree> {
    let mut list = Vec::new();
    let mut current: Option<ListedWorktree> = None;
    for line in out.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(entry) = current.take() {
                list.push(entry);
            }
            current = Some(ListedWorktree {
                path: PathBuf::from(path),
                branch: None,
                prunable: false,
            });
        } else if let Some(entry) = current.as_mut() {
            if let Some(branch) = line.strip_prefix("branch ") {
                entry.branch = Some(
                    branch
                        .strip_prefix("refs/heads/")
                        .unwrap_or(branch)
                        .to_owned(),
                );
            } else if line == "prunable" || line.starts_with("prunable ") {
                entry.prunable = true;
            }
        }
    }
    if let Some(entry) = current {
        list.push(entry);
    }
    list
}

/// A local branch, its tip, and where it is checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBranch {
    pub name: String,
    pub tip: String,
    pub checked_out: Option<PathBuf>,
}

/// Every local branch, by name, with the checkout that has it, if any.
pub async fn local_branches(workspace: &Path) -> Result<Vec<LocalBranch>, String> {
    let out = run(
        workspace,
        &[
            "for-each-ref",
            "--format=%(refname:short)%09%(objectname)",
            "refs/heads",
        ],
    )
    .await?;
    let listed = worktree_list(workspace).await.unwrap_or_default();
    Ok(out
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(name, tip)| LocalBranch {
            name: name.to_owned(),
            tip: tip.to_owned(),
            checked_out: listed
                .iter()
                .find(|entry| !entry.prunable && entry.branch.as_deref() == Some(name))
                .map(|entry| entry.path.clone()),
        })
        .collect())
}

/// Check a branch name the way `git branch` would, and refuse a name that is a
/// remote-tracking branch, since robi does not push.
pub async fn check_branch_name(workspace: &Path, name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("name a branch to merge into".into());
    }
    if run(workspace, &["check-ref-format", "--branch", name])
        .await
        .is_err()
    {
        return Err(format!("`{name}` is not a valid branch name"));
    }
    let remote = format!("refs/remotes/{name}");
    if run(workspace, &["show-ref", "--verify", "--quiet", &remote])
        .await
        .is_ok()
    {
        return Err(format!(
            "`{name}` is a remote branch. robi lands work on local branches only; name a local branch and push it yourself"
        ));
    }
    Ok(())
}

/// What `git merge-tree --write-tree` says about merging two commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeTree {
    /// The paths that conflict. Empty when the merge is clean.
    pub conflicts: Vec<String>,
}

/// Trial-merge `ours` and `theirs` without touching any working tree.
pub async fn merge_tree(workspace: &Path, ours: &str, theirs: &str) -> Result<MergeTree, String> {
    let args = [
        "merge-tree",
        "--write-tree",
        "--name-only",
        "--no-messages",
        ours,
        theirs,
    ];
    let output = run_raw(workspace, &args, &[]).await?;
    match output.exit_code {
        0 => Ok(MergeTree {
            conflicts: Vec::new(),
        }),
        1 => {
            // The first line is the tree, then one conflicting path per line.
            let mut conflicts: Vec<String> = output
                .stdout
                .lines()
                .skip(1)
                .take_while(|line| !line.is_empty())
                .map(str::to_owned)
                .collect();
            conflicts.dedup();
            Ok(MergeTree { conflicts })
        }
        _ => Err(failure(&args, &output)),
    }
}

/// Paths `git diff --name-only` reports between two commits.
pub async fn changed_files(cwd: &Path, from: &str, to: &str) -> Result<Vec<String>, String> {
    let out = run(cwd, &["diff", "--name-only", from, to]).await?;
    Ok(out.lines().map(str::to_owned).collect())
}

/// Paths with uncommitted changes in a checkout, staged or not, untracked too.
pub async fn dirty_files(cwd: &Path) -> Result<Vec<String>, String> {
    let out = run(
        cwd,
        &["status", "--porcelain", "-z", "--untracked-files=all"],
    )
    .await?;
    let mut files = Vec::new();
    let mut entries = out.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        let (status, path) = entry.split_at(entry.len().min(3));
        files.push(path.to_owned());
        // A rename prints the old path as the next entry.
        if status.starts_with('R') || status.starts_with('C') {
            entries.next();
        }
    }
    Ok(files)
}

/// Paths still unmerged in a tree that is mid-merge or mid-rebase.
pub async fn conflicted_files(worktree: &Path) -> Result<Vec<String>, String> {
    let out = run(worktree, &["diff", "--name-only", "--diff-filter=U"]).await?;
    let mut files: Vec<String> = out.lines().map(str::to_owned).collect();
    files.dedup();
    Ok(files)
}

/// Stage every change in the tree and commit it with the user's identity.
pub async fn commit_all(worktree: &Path, message: &str) -> Result<(), String> {
    run(worktree, &["add", "-A"]).await?;
    run(worktree, &["commit", "--no-verify", "-q", "-m", message])
        .await
        .map(|_| ())
}

/// Save the tree's uncommitted work, untracked files included, as a commit at
/// `reference`. The branch, the index, and the files do not change. `Ok(None)`
/// when there is nothing to save.
///
/// A temporary index keeps the real one untouched; `git stash create` would
/// drop untracked files.
pub async fn snapshot(worktree: &Path, reference: &str) -> Result<Option<String>, String> {
    let index = std::env::temp_dir().join(format!(
        "robi-snapshot-{}.index",
        reference.rsplit('/').next().unwrap_or("tree")
    ));
    let index_text = index.to_string_lossy().into_owned();
    let mut env: Vec<(&str, &str)> = vec![("GIT_INDEX_FILE", &index_text)];
    env.extend(ROBI_IDENTITY);
    let result = async {
        run_env(worktree, &["read-tree", "HEAD"], &env).await?;
        run_env(worktree, &["add", "-A"], &env).await?;
        let tree = run_env(worktree, &["write-tree"], &env).await?;
        let tree = tree.trim();
        let head_tree = run(worktree, &["rev-parse", "HEAD^{tree}"]).await?;
        if head_tree.trim() == tree {
            return Ok(None);
        }
        let commit = run_env(
            worktree,
            &[
                "commit-tree",
                tree,
                "-p",
                "HEAD",
                "-m",
                "robi: uncommitted work saved when the worktree was removed",
            ],
            &env,
        )
        .await?;
        let commit = commit.trim().to_owned();
        run(worktree, &["update-ref", reference, &commit]).await?;
        Ok(Some(commit))
    }
    .await;
    let _ = std::fs::remove_file(&index);
    result
}

/// Put a snapshot's changes back into a tree as uncommitted work.
///
/// A three-way apply, so a branch that moved since still takes the changes.
/// Returns the paths left with conflict markers; the build goes on either way.
pub async fn restore_snapshot(worktree: &Path, commit: &str) -> Result<Vec<String>, String> {
    let applied = run_raw(
        worktree,
        &["cherry-pick", "--no-commit", "--allow-empty", commit],
        &ROBI_IDENTITY,
    )
    .await?;
    let conflicts = if applied.exit_code == 0 {
        Vec::new()
    } else {
        conflicted_files(worktree).await.unwrap_or_default()
    };
    let _ = run(worktree, &["cherry-pick", "--quit"]).await;
    // Unstage: the work was uncommitted, and is again.
    run(worktree, &["reset", "-q"]).await?;
    Ok(conflicts)
}

/// Delete a ref, ignoring one that is already gone.
pub async fn delete_ref(cwd: &Path, reference: &str) {
    let _ = run(cwd, &["update-ref", "-d", reference]).await;
}

/// Merge `commit` into the tree's branch. `Ok(conflicts)`: empty when the merge
/// committed, the conflicting paths when it stopped.
pub async fn merge_into(
    worktree: &Path,
    commit: &str,
    message: &str,
) -> Result<Vec<String>, String> {
    let args = ["merge", "--no-ff", "--no-verify", "-m", message, commit];
    let output = run_raw(worktree, &args, &[]).await?;
    if output.exit_code == 0 {
        return Ok(Vec::new());
    }
    let conflicts = conflicted_files(worktree).await.unwrap_or_default();
    if conflicts.is_empty() {
        let _ = run(worktree, &["merge", "--abort"]).await;
        return Err(failure(&args, &output));
    }
    Ok(conflicts)
}

/// Rebase the tree's branch onto `commit`. Same answer as [`merge_into`].
pub async fn rebase_onto(
    worktree: &Path,
    commit: &str,
    from: Option<&str>,
) -> Result<Vec<String>, String> {
    // With `from`, only the commits after it move: `git rebase --onto commit from`.
    let args: Vec<&str> = match from {
        Some(from) => vec!["rebase", "--no-autostash", "--onto", commit, from],
        None => vec!["rebase", "--no-autostash", commit],
    };
    let output = run_raw(worktree, &args, &[]).await?;
    if output.exit_code == 0 {
        return Ok(Vec::new());
    }
    let conflicts = conflicted_files(worktree).await.unwrap_or_default();
    if conflicts.is_empty() {
        let _ = run(worktree, &["rebase", "--abort"]).await;
        return Err(failure(&args, &output));
    }
    Ok(conflicts)
}

/// Abandon whatever is in progress in the tree.
pub async fn abort(worktree: &Path, what: InProgress) -> Result<(), String> {
    let args: &[&str] = match what {
        InProgress::Merge => &["merge", "--abort"],
        InProgress::Rebase { .. } => &["rebase", "--abort"],
        InProgress::CherryPick => &["cherry-pick", "--abort"],
    };
    run(worktree, args).await.map(|_| ())
}

/// Resolve one conflicting path by taking one side whole, then stage it.
///
/// `ours` is the session's side. In a rebase git swaps the two, so the caller
/// says which operation is running.
pub async fn take_side(
    worktree: &Path,
    path: &str,
    session_side: bool,
    rebasing: bool,
) -> Result<(), String> {
    let ours = session_side != rebasing;
    let flag = if ours { "--ours" } else { "--theirs" };
    run(worktree, &["checkout", flag, "--", path]).await?;
    run(worktree, &["add", "--", path]).await.map(|_| ())
}

/// Finish a merge whose conflicts are all staged, or continue a rebase.
pub async fn conclude(worktree: &Path, what: InProgress) -> Result<(), String> {
    match what {
        InProgress::Merge => run(worktree, &["commit", "--no-edit", "--no-verify", "-q"])
            .await
            .map(|_| ()),
        InProgress::Rebase { .. } => run(worktree, &["rebase", "--continue"]).await.map(|_| ()),
        InProgress::CherryPick => run(worktree, &["cherry-pick", "--continue"])
            .await
            .map(|_| ()),
    }
}

/// Make a commit object from a tree, without touching any checkout.
pub async fn commit_tree(
    cwd: &Path,
    tree: &str,
    parents: &[&str],
    message: &str,
) -> Result<String, String> {
    let mut args = vec!["commit-tree", tree];
    for parent in parents {
        args.push("-p");
        args.push(parent);
    }
    args.push("-m");
    args.push(message);
    run(cwd, &args).await.map(|out| out.trim().to_owned())
}

/// Move a branch to `new` only if it is still at `old`. `old` of `None`
/// creates the branch and fails if one appeared meanwhile.
pub async fn update_branch(
    cwd: &Path,
    branch: &str,
    new: &str,
    old: Option<&str>,
) -> Result<(), String> {
    let reference = format!("refs/heads/{branch}");
    let old = old.unwrap_or("0000000000000000000000000000000000000000");
    run(cwd, &["update-ref", &reference, new, old])
        .await
        .map(|_| ())
}

/// Land `branch` on the branch the host has checked out.
pub async fn land_in_checkout(
    host: &Path,
    branch: &str,
    strategy: crate::domain::chat_session::model::MergeStrategy,
    message: &str,
) -> Result<(), String> {
    use crate::domain::chat_session::model::MergeStrategy;
    match strategy {
        MergeStrategy::Merge => run(
            host,
            &["merge", "--no-ff", "--no-verify", "-m", message, branch],
        )
        .await
        .map(|_| ()),
        MergeStrategy::Squash => {
            run(host, &["merge", "--squash", branch]).await?;
            run(host, &["commit", "--no-verify", "-q", "-m", message])
                .await
                .map(|_| ())
        }
        MergeStrategy::Rebase => run(host, &["merge", "--ff-only", branch]).await.map(|_| ()),
    }
}

/// `git reset --hard <commit>` in the tree.
pub async fn reset_hard(worktree: &Path, commit: &str) -> Result<(), String> {
    run(worktree, &["reset", "--hard", "-q", commit])
        .await
        .map(|_| ())
}

// ---------------------------------------------------------------------------
// Commit, squash, and the hooks they run. See `history.rs`.

/// How long a commit that runs the repository's hooks may take. A `pre-commit`
/// that lints a large tree needs more than the plain git limit.
pub const HOOK_TIMEOUT: Duration = Duration::from_secs(300);

/// The hooks `git commit` runs, in the order it runs them.
pub const COMMIT_HOOKS: [&str; 4] = [
    "pre-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
];

/// One changed path in the tree, as `git status` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedPath {
    pub path: String,
    /// `added`, `modified`, `deleted`, `renamed`, or `untracked`.
    pub status: &'static str,
}

/// Every changed path in the tree, staged or not, untracked files one by one.
pub async fn changed_paths(worktree: &Path) -> Result<Vec<ChangedPath>, String> {
    let out = run(
        worktree,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )
    .await?;
    let mut paths = Vec::new();
    let mut fields = out.split('\0').filter(|field| !field.is_empty());
    while let Some(entry) = fields.next() {
        if entry.len() < 4 {
            continue;
        }
        let (code, path) = entry.split_at(3);
        let code = code.trim_end();
        let status = if code == "??" {
            "untracked"
        } else if code.contains('R') {
            // `-z` puts the old name in the next field.
            let _ = fields.next();
            "renamed"
        } else if code.contains('D') {
            "deleted"
        } else if code.contains('A') {
            "added"
        } else {
            "modified"
        };
        paths.push(ChangedPath {
            path: path.to_owned(),
            status,
        });
    }
    paths.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(paths)
}

/// A pathspec that git reads literally: no globs, no magic.
fn literal(path: &str) -> String {
    format!(":(literal){path}")
}

/// What a commit of `paths` would change against `HEAD`, without touching the
/// real index: `(numstat, patch)`. `None` takes every change.
///
/// A temporary index, like [`snapshot`], so untracked files count.
pub async fn pending_diff(
    worktree: &Path,
    paths: Option<&[String]>,
    from: &str,
) -> Result<(String, String), String> {
    let index = std::env::temp_dir().join(format!(
        "robi-pending-{}-{}.index",
        std::process::id(),
        uuid::Uuid::now_v7().simple()
    ));
    let index_text = index.to_string_lossy().into_owned();
    let env = [("GIT_INDEX_FILE", index_text.as_str())];
    let result = async {
        run_env(worktree, &["read-tree", "HEAD"], &env).await?;
        let mut add = vec!["add".to_owned(), "-A".to_owned(), "--".to_owned()];
        match paths {
            Some(paths) => add.extend(paths.iter().map(|path| literal(path))),
            None => add.push(".".to_owned()),
        }
        let add: Vec<&str> = add.iter().map(String::as_str).collect();
        run_env(worktree, &add, &env).await?;
        let numstat = run_env(worktree, &["diff", "--cached", "--numstat", from], &env).await?;
        let patch = run_env(worktree, &["diff", "--cached", "--no-color", from], &env).await?;
        Ok((numstat, patch))
    }
    .await;
    let _ = std::fs::remove_file(&index);
    result
}

/// Total lines added and removed in a `--numstat` listing. Binary files count
/// as neither.
pub fn numstat_totals(numstat: &str) -> (usize, usize) {
    numstat
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let added = parts.next()?.parse::<usize>().ok()?;
            let removed = parts.next()?.parse::<usize>().ok()?;
            Some((added, removed))
        })
        .fold((0, 0), |(a, r), (added, removed)| (a + added, r + removed))
}

/// The hook files `git commit` would run in this tree, by name, with their
/// contents. `core.hooksPath` is honoured; a file that is not executable is
/// skipped, as git skips it.
pub async fn commit_hooks(worktree: &Path) -> Vec<(String, Vec<u8>)> {
    let Ok(dir) = run(worktree, &["rev-parse", "--git-path", "hooks"]).await else {
        return Vec::new();
    };
    let dir = dir.trim();
    let dir = if Path::new(dir).is_absolute() {
        PathBuf::from(dir)
    } else {
        worktree.join(dir)
    };
    let mut found = Vec::new();
    for name in COMMIT_HOOKS {
        let path = dir.join(name);
        if !is_executable(&path) {
            continue;
        }
        if let Ok(content) = std::fs::read(&path) {
            found.push((name.to_owned(), content));
        }
    }
    found
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// One digest for a set of hooks: their names and contents. A changed hook is
/// a new digest, so it needs approving again.
pub fn hooks_digest(hooks: &[(String, Vec<u8>)]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"robi-commit-hooks\0");
    for (name, content) in hooks {
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
        hasher.update(content);
        hasher.update(b"\0");
    }
    format!("hooks-{:x}", hasher.finalize())
}

/// How a commit ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Committed {
    /// The new commit.
    Done(String),
    /// Git refused, with its output: a hook failed, or nothing was staged.
    Refused(String),
}

/// Stage `paths` (every change when `None`) and commit only those, with the
/// user's identity. `verify` runs the repository's hooks; `amend` folds the
/// change into `HEAD`.
pub async fn commit_paths(
    worktree: &Path,
    paths: Option<&[String]>,
    message: &str,
    amend: bool,
    verify: bool,
) -> Result<Committed, String> {
    let mut add = vec!["add".to_owned(), "-A".to_owned(), "--".to_owned()];
    let mut only: Vec<String> = Vec::new();
    match paths {
        Some(paths) => {
            add.extend(paths.iter().map(|path| literal(path)));
            only.extend(paths.iter().map(|path| literal(path)));
        }
        None => add.push(".".to_owned()),
    }
    let add: Vec<&str> = add.iter().map(String::as_str).collect();
    run(worktree, &add).await?;
    let mut args = vec!["commit", "-q", "-m", message];
    if amend {
        args.push("--amend");
    }
    if !verify {
        args.push("--no-verify");
    }
    if !only.is_empty() {
        // `--only` with paths: whatever else is staged stays staged and out
        // of this commit.
        args.push("--only");
        args.push("--");
        args.extend(only.iter().map(String::as_str));
    }
    let output = run_raw_within(worktree, &args, &[], HOOK_TIMEOUT).await?;
    if output.exit_code != 0 {
        let mut text = String::new();
        for part in [output.stdout.trim(), output.stderr.trim()] {
            if !part.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(part);
            }
        }
        if output.killed {
            text.push_str(&format!(
                "\nThe commit was stopped after {} seconds.",
                HOOK_TIMEOUT.as_secs()
            ));
        }
        if text.is_empty() {
            text = "git commit failed".to_owned();
        }
        return Ok(Committed::Refused(text));
    }
    let head = rev_parse(worktree, "HEAD")
        .await
        .ok_or_else(|| "the commit left no HEAD".to_owned())?;
    Ok(Committed::Done(head))
}

/// Drop a session's **Undo squash** refs. Called wherever the tree goes away,
/// so the refs never outlive their use.
pub async fn forget_undo(cwd: &Path, session: robi_core::ids::SessionId) {
    delete_ref(cwd, &super::paths::undo_before_ref(session)).await;
    delete_ref(cwd, &super::paths::undo_after_ref(session)).await;
}

/// `git reset --soft <commit>`: move the branch, keep the index and the files.
pub async fn reset_soft(worktree: &Path, commit: &str) -> Result<(), String> {
    run(worktree, &["reset", "--soft", "-q", commit])
        .await
        .map(|_| ())
}

/// Point `reference` at `commit`.
pub async fn set_ref(cwd: &Path, reference: &str, commit: &str) -> Result<(), String> {
    run(cwd, &["update-ref", reference, commit])
        .await
        .map(|_| ())
}

/// The commits on `HEAD` that `base` does not have, oldest first:
/// `(sha, subject)`.
pub async fn commits_since(worktree: &Path, base: &str) -> Result<Vec<(String, String)>, String> {
    let range = format!("{base}..HEAD");
    let out = run(worktree, &["log", "--reverse", "--format=%H%x00%s", &range]).await?;
    Ok(out
        .lines()
        .filter_map(|line| {
            let (sha, subject) = line.split_once('\0')?;
            Some((sha.to_owned(), subject.to_owned()))
        })
        .collect())
}

/// The full message of the commit at `rev`.
pub async fn commit_message(worktree: &Path, rev: &str) -> Option<String> {
    run(worktree, &["log", "-1", "--format=%B", rev])
        .await
        .ok()
        .map(|text| text.trim_end().to_owned())
}

/// The subjects of the last `count` commits, newest first, for the drafter to
/// copy the repository's style from.
pub async fn recent_subjects(worktree: &Path, count: usize) -> Vec<String> {
    let count = count.to_string();
    run(worktree, &["log", "--format=%s", "-n", &count])
        .await
        .map(|out| out.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The patch between two commits.
pub async fn diff_between(cwd: &Path, from: &str, to: &str) -> Result<(String, String), String> {
    let numstat = run(cwd, &["diff", "--numstat", from, to]).await?;
    let patch = run(cwd, &["diff", "--no-color", from, to]).await?;
    Ok((numstat, patch))
}

/// The remote-tracking branch `branch` follows, such as `origin/main`.
pub async fn upstream_of(cwd: &Path, branch: &str) -> Option<String> {
    let spec = format!("{branch}@{{upstream}}");
    run(
        cwd,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", &spec],
    )
    .await
    .ok()
    .map(|out| out.trim().to_owned())
    .filter(|name| !name.is_empty())
}

/// The repository's remotes.
pub async fn remotes(cwd: &Path) -> Vec<String> {
    run(cwd, &["remote"])
        .await
        .map(|out| out.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// `git fetch <remote> <branch>`, so `refs/remotes/<remote>/<branch>` is
/// current. Never prompts: a remote that wants a password fails instead.
pub async fn fetch(cwd: &Path, remote: &str, branch: &str) -> Result<(), String> {
    let env = remote_env();
    let extra: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    run_env(
        cwd,
        &["fetch", "--quiet", "--no-tags", remote, branch],
        &extra,
    )
    .await
    .map(|_| ())
}

/// How long a push may take before it is stopped.
pub const PUSH_TIMEOUT: Duration = Duration::from_secs(180);

/// What a command that talks to a remote needs from the user's environment:
/// the login shell's `PATH`, for a credential helper such as `gh` or
/// `git-credential-osxkeychain`, and the SSH agent. Nothing here can prompt.
pub fn remote_env() -> Vec<(String, String)> {
    let mut env = vec![("PATH".to_owned(), crate::agent::mcp::login_path())];
    for key in [
        "SSH_AUTH_SOCK",
        "GIT_SSH",
        "GIT_SSH_COMMAND",
        "USER",
        "XDG_CONFIG_HOME",
        "GH_CONFIG_DIR",
    ] {
        if let Ok(value) = std::env::var(key) {
            env.push((key.to_owned(), value));
        }
    }
    env
}

/// The push's ending, read from git's words. Robi fetches nothing to decide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pushed {
    Done,
    /// Rejected as not a fast-forward: the remote has commits the local branch
    /// does not, as after a squash or an amend.
    NotFastForward(String),
    /// `--force-with-lease` refused: the remote moved since the last fetch.
    StaleLease(String),
}

/// `git push -u <remote> <branch>`, or with `--force-with-lease
/// --force-if-includes` when `force`. Runs on the host with the user's own
/// credentials.
pub async fn push(
    worktree: &Path,
    remote: &str,
    branch: &str,
    force: bool,
) -> Result<Pushed, String> {
    let env = remote_env();
    let extra: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let refspec = format!("{branch}:refs/heads/{branch}");
    let mut args = vec!["push", "--porcelain", "-u"];
    if force {
        args.extend(["--force-with-lease", "--force-if-includes"]);
    }
    args.extend([remote, refspec.as_str()]);
    let output = run_raw_within(worktree, &args, &extra, PUSH_TIMEOUT).await?;
    let text = [output.stdout.trim(), output.stderr.trim()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if output.exit_code == 0 {
        return Ok(Pushed::Done);
    }
    match classify_push(&text, force) {
        Some(refusal) => Ok(refusal),
        None if text.is_empty() => Err("git push failed".to_owned()),
        None => Err(text),
    }
}

/// Which refusal git's output describes, if it is one robi acts on.
pub fn classify_push(text: &str, force: bool) -> Option<Pushed> {
    if text.contains("stale info") {
        return Some(Pushed::StaleLease(text.to_owned()));
    }
    let rejected = text.contains("[rejected]")
        || text.contains("non-fast-forward")
        || text.contains("fetch first");
    (rejected && !force).then(|| Pushed::NotFastForward(text.to_owned()))
}

/// The URL `remote` names: the forge it is on, whatever `pushurl` says.
pub async fn remote_url(cwd: &Path, remote: &str) -> Option<String> {
    run(cwd, &["remote", "get-url", remote])
        .await
        .ok()
        .map(|out| out.trim().to_owned())
        .filter(|url| !url.is_empty())
}

/// Commits on `HEAD` that `reference` does not have.
pub async fn ahead_of(worktree: &Path, reference: &str) -> Option<usize> {
    run(
        worktree,
        &["rev-list", "--count", &format!("{reference}..HEAD")],
    )
    .await
    .ok()
    .and_then(|out| out.trim().parse().ok())
}

/// Each commit's full message beyond `base`, oldest first.
pub async fn messages_since(worktree: &Path, base: &str) -> Vec<String> {
    run(
        worktree,
        &[
            "log",
            "--reverse",
            "--format=%B%x1e",
            &format!("{base}..HEAD"),
        ],
    )
    .await
    .map(|out| {
        out.split('\u{1e}')
            .map(|message| message.trim().to_owned())
            .filter(|message| !message.is_empty())
            .collect()
    })
    .unwrap_or_default()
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
            tracked_floor_files(&path, &[]).await.unwrap(),
            vec!["server.pem"]
        );
        let pattern = crate::domain::settings::hide::HidePattern::parse("?.txt")
            .unwrap()
            .unwrap();
        assert_eq!(
            tracked_floor_files(&path, &[pattern]).await.unwrap(),
            vec!["a.txt", "server.pem"]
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
