//! The share table: which host directories the VM's virtio-fs server exports.
//!
//! The agent is root in the guest, so anything the guest sets up, the agent can
//! undo (see the design doc, "The rule"). The share table is one of the few
//! boundaries the host draws, and a path it cannot hide is a path it must not
//! export. So this module does not hide anything: it either builds a table whose
//! every directory is safe to export whole, or it refuses, and the refusal names
//! the cause and the mechanism that can do it.
//!
//! Pure with respect to the VM. It does read the filesystem (canonicalise, the
//! floor walk over grants, the shared git config), so callers run
//! [`ShareTable::build`] on the blocking pool.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::agent::sandbox::container::host::{grants, linked_git_dir};
use crate::agent::sandbox::masks;
use crate::agent::sandbox::profile::{credential_dirs, Profile, WriteAccess};

/// Where the session's tree appears in the guest.
pub const WORKSPACE: &str = "/workspace";

/// Read-write or read-only. Read-only is enforced by the host's virtio-fs
/// server (spike S3), so a guest `remount,rw` does not change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShareMode {
    ReadOnly,
    ReadWrite,
}

impl ShareMode {
    fn tag(self) -> &'static str {
        match self {
            ShareMode::ReadOnly => "ro",
            ShareMode::ReadWrite => "rw",
        }
    }
}

/// One exported directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    /// The canonical host directory.
    pub source: PathBuf,
    /// Where the guest sees it.
    pub guest: PathBuf,
    pub mode: ShareMode,
}

/// The host paths a share must never equal or contain, beyond the credential
/// directories every mechanism keeps closed.
#[derive(Debug, Clone)]
pub struct Protected {
    /// The invoking user's home.
    pub home: PathBuf,
    /// `~/.robi/microvm`: disks, `run.pid`, microsandbox's own home.
    pub microvm_state: PathBuf,
}

/// Why a session cannot run under `microvm`. Each message names the cause and
/// what to do about it.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Refusal {
    #[error(
        "the microvm sandbox cannot run a session in the main checkout: sharing it would expose \
         .git, every other session's tree, and the secret files, and none of those can be hidden \
         from a guest where the agent is root. Run the session in its own worktree, or set \
         sandbox_mechanism to container"
    )]
    RootSession,
    #[error(
        "the microvm sandbox cannot share {0}: it equals or contains {1}. Grant a narrower \
         directory, or set sandbox_mechanism to container"
    )]
    ProtectedAncestor(PathBuf, PathBuf),
    #[error(
        "the microvm sandbox cannot share {0}: it contains the main checkout, which holds .git, \
         the other sessions' trees, and the secret files. Grant a narrower directory"
    )]
    ContainsMainCheckout(PathBuf),
    #[error(
        "the microvm sandbox cannot share {share}: it contains {file}, a secret file that was \
         not granted by name, and a guest where the agent is root cannot hide it. Grant a \
         narrower directory, or set sandbox_mechanism to container"
    )]
    FloorFileInGrant { share: PathBuf, file: PathBuf },
    #[error(
        "the microvm sandbox cannot enforce the session rule on {rule}: it is inside the shared \
         directory {share}, and a guest where the agent is root cannot hide or protect it. Remove \
         the rule or the grant, or set sandbox_mechanism to container"
    )]
    DenyInsideShare { rule: PathBuf, share: PathBuf },
    #[error(
        "the shared git configuration {config} embeds credentials in the remote `{remote}`, and \
         the guest can read that file. Remove the userinfo from the URL and use a credential \
         helper on the host"
    )]
    CredentialsInGitConfig { config: PathBuf, remote: String },
    #[error(
        "the read-only share {inner} sits inside the read-write share {outer}, which already \
         exposes it for writing. Grant the directory read-write or do not grant the outer one"
    )]
    ReadOnlyInReadWrite { inner: PathBuf, outer: PathBuf },
    #[error(
        "`services` and `service_network` do not apply to the microvm sandbox: nothing on the \
         host network is reachable from the guest. Run the service in the sandbox with \
         `docker compose`, or set sandbox_mechanism to container"
    )]
    ServicesDeclared,
    #[error(
        "the microvm sandbox cannot boot the image `{0}`: it names a host path, which \
         microsandbox would export to the guest as its root filesystem, outside the share table. \
         Name a registry image such as `robi/agent-docker:1`"
    )]
    ImagePath(String),
    #[error("the microvm sandbox cannot boot the image archive {path}: {reason}")]
    ImageArchive { path: PathBuf, reason: String },
    #[error(
        "the microvm sandbox cannot boot the image archive {path}: it is inside {tree}, and its \
         contents would become the guest's filesystem. Save the archive somewhere else"
    )]
    ImageArchiveProtected { path: PathBuf, tree: PathBuf },
    #[error("the microvm sandbox could not read {path}: {reason}")]
    Unreadable { path: PathBuf, reason: String },
}

/// The exports, sorted and hashed. Part of the VM's identity: a different table
/// boots a different VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareTable {
    shares: Vec<Share>,
    hash: String,
}

impl ShareTable {
    /// Builds the table for one call's profile, or refuses.
    pub fn build(profile: &Profile, protected: &Protected) -> Result<Self, Refusal> {
        let workspace = canonical(&profile.workspace)?;
        // A root session shares the main checkout whole. So does a session whose
        // profile asks for the floor inside its tree: the floor is the set of
        // paths a guest cannot be made to hide.
        let Some(main) = main_checkout(&workspace).filter(|_| !profile.workspace_floor) else {
            return Err(Refusal::RootSession);
        };
        let writable = profile.write == WriteAccess::ReadWrite;
        let mut shares = vec![Share {
            source: workspace.clone(),
            guest: PathBuf::from(WORKSPACE),
            mode: mode(writable),
        }];

        // Plan mode's one writable directory, nested over the read-only tree.
        for path in &profile.extra_writes {
            let Some(path) = existing(path)? else {
                continue;
            };
            shares.push(Share {
                guest: rebase(&workspace, &path),
                source: path,
                mode: ShareMode::ReadWrite,
            });
        }

        // A linked worktree's `.git` is a pointer file. The directory it names
        // is shared on its own, read-only, at its host path so the pointer
        // resolves. Nothing else under the main checkout is.
        let mut git_config = None;
        let dot_git = workspace.join(".git");
        if dot_git.is_file() {
            if let Some(common) = linked_git_dir(&dot_git) {
                git_config = Some(common.join("config"));
                shares.push(Share {
                    guest: common.clone(),
                    source: common,
                    mode: ShareMode::ReadOnly,
                });
            }
        }

        // Explicit grants. Inside the tree they add nothing the tree does not
        // already export, unless the tree is read-only and the grant writable.
        for grant in grants(profile) {
            let Some(path) = existing(&grant.path)? else {
                continue;
            };
            // Only directories can be shared. A file grant is skipped rather
            // than refused: inside the tree the file is already exported with
            // it, and outside it the guest simply does not see the file.
            if !path.is_dir() {
                tracing::debug!(path = %path.display(), "microvm skips a file grant");
                continue;
            }
            let want = mode(grant.writable);
            if path.starts_with(&workspace) {
                let covered = writable || want == ShareMode::ReadOnly;
                if covered || shares.iter().any(|share| share.source == path) {
                    continue;
                }
            }
            shares.push(Share {
                guest: rebase(&workspace, &path),
                source: path,
                mode: want,
            });
        }

        // One export per guest path, the writable one when two disagree, in an
        // order that does not depend on the order of the grants.
        shares.sort_by(|a, b| a.guest.cmp(&b.guest).then(b.mode.cmp(&a.mode)));
        shares.dedup_by(|later, kept| later.guest == kept.guest && later.source == kept.source);

        check_protected(&shares, &main, protected)?;
        check_floor(profile, &shares, &workspace)?;
        check_denies(profile, &shares)?;
        check_nesting(&shares)?;
        if let Some(config) = git_config {
            check_git_config(&config)?;
        }

        let hash = hash_shares(&shares);
        Ok(Self { shares, hash })
    }

    pub fn shares(&self) -> &[Share] {
        &self.shares
    }

    /// Identity of the exports: the VM is recreated when it changes.
    pub fn hash(&self) -> &str {
        &self.hash
    }
}

/// The main checkout a worktree at `<root>/.robi/worktrees/<id>` belongs to.
/// `None` for any other directory, which is a root session.
pub fn main_checkout(workspace: &Path) -> Option<PathBuf> {
    workspace
        .parent()
        .filter(|parent| parent.ends_with(crate::agent::worktree::paths::WORKTREES_DIR))
        .and_then(|parent| parent.parent())
        .and_then(|robi| robi.parent())
        .map(Path::to_path_buf)
}

/// The path the guest sees for a host path under the tree.
pub fn rebase(workspace: &Path, path: &Path) -> PathBuf {
    match path.strip_prefix(workspace) {
        Ok(relative) if relative.as_os_str().is_empty() => PathBuf::from(WORKSPACE),
        Ok(relative) => Path::new(WORKSPACE).join(relative),
        Err(_) => path.to_path_buf(),
    }
}

fn mode(writable: bool) -> ShareMode {
    if writable {
        ShareMode::ReadWrite
    } else {
        ShareMode::ReadOnly
    }
}

fn canonical(path: &Path) -> Result<PathBuf, Refusal> {
    path.canonicalize().map_err(|err| Refusal::Unreadable {
        path: path.to_path_buf(),
        reason: err.to_string(),
    })
}

/// The canonical path, or `None` when it does not exist: a grant of a path that
/// is not there shares nothing.
fn existing(path: &Path) -> Result<Option<PathBuf>, Refusal> {
    if !path.exists() {
        return Ok(None);
    }
    canonical(path).map(Some)
}

/// Check 2 and 3: no ancestor of a protected tree, and never the main checkout.
fn check_protected(shares: &[Share], main: &Path, protected: &Protected) -> Result<(), Refusal> {
    let mut trees: Vec<PathBuf> = vec![PathBuf::from("/"), protected.home.clone()];
    trees.extend(credential_dirs(&protected.home));
    trees.push(protected.microvm_state.clone());
    for run in ["/var/run", "/run"] {
        trees.push(PathBuf::from(run));
        if let Ok(real) = Path::new(run).canonicalize() {
            trees.push(real);
        }
    }
    // Whatever the paths were spelled as, compare them canonical.
    let trees: Vec<PathBuf> = trees
        .into_iter()
        .map(|tree| tree.canonicalize().unwrap_or(tree))
        .collect();
    for share in shares {
        for tree in &trees {
            // `starts_with` is true when the share equals the tree or contains it.
            if tree.starts_with(&share.source) {
                return Err(Refusal::ProtectedAncestor(
                    share.source.clone(),
                    tree.clone(),
                ));
            }
        }
        if main.starts_with(&share.source) {
            return Err(Refusal::ContainsMainCheckout(share.source.clone()));
        }
    }
    Ok(())
}

/// Check 4: a floor file inside a directory grant, not granted by name.
///
/// The tree itself is not walked: [`ShareTable::build`] only accepts a session
/// whose profile opens the floor inside it. The walk is the same the container
/// mechanism's masks use, so the two cannot disagree about what the floor is.
fn check_floor(profile: &Profile, shares: &[Share], workspace: &Path) -> Result<(), Refusal> {
    let found = masks::floor_files(profile).map_err(|reason| Refusal::Unreadable {
        path: workspace.to_path_buf(),
        reason,
    })?;
    for file in found {
        let canon = file.canonicalize().unwrap_or(file);
        // Under the tree the floor is open by design.
        if canon.starts_with(workspace) {
            continue;
        }
        if let Some(share) = shares.iter().find(|share| canon.starts_with(&share.source)) {
            return Err(Refusal::FloorFileInGrant {
                share: share.source.clone(),
                file: canon,
            });
        }
    }
    Ok(())
}

/// Check 5: a session deny rule at or under a share. The host cannot enforce it
/// and the guest cannot be trusted to, so the command is refused.
fn check_denies(profile: &Profile, shares: &[Share]) -> Result<(), Refusal> {
    for rule in profile.deny_reads.iter().chain(&profile.deny_writes) {
        let rule = rule.canonicalize().unwrap_or_else(|_| rule.clone());
        if let Some(share) = shares.iter().find(|share| rule.starts_with(&share.source)) {
            return Err(Refusal::DenyInsideShare {
                rule,
                share: share.source.clone(),
            });
        }
    }
    Ok(())
}

/// Check 8: a read-only share inside a read-write one is only a picture of a
/// boundary. The other way round (Plan mode) is a real one.
fn check_nesting(shares: &[Share]) -> Result<(), Refusal> {
    for inner in shares.iter().filter(|s| s.mode == ShareMode::ReadOnly) {
        for outer in shares.iter().filter(|s| s.mode == ShareMode::ReadWrite) {
            if inner.source != outer.source && inner.source.starts_with(&outer.source) {
                return Err(Refusal::ReadOnlyInReadWrite {
                    inner: inner.source.clone(),
                    outer: outer.source.clone(),
                });
            }
        }
    }
    Ok(())
}

/// Check 6: userinfo in a remote URL of the shared git config.
fn check_git_config(config: &Path) -> Result<(), Refusal> {
    let Ok(text) = std::fs::read_to_string(config) else {
        return Ok(());
    };
    match credentials_in_git_config(&text) {
        Some(remote) => Err(Refusal::CredentialsInGitConfig {
            config: config.to_path_buf(),
            remote,
        }),
        None => Ok(()),
    }
}

/// The name of the first remote or `url.*` section whose URL carries
/// credentials. `https://user:token@host` and `https://token@host` count; a
/// bare `ssh://git@host` is a user name, not a secret.
pub fn credentials_in_git_config(text: &str) -> Option<String> {
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(header) = line.strip_prefix('[') {
            section = header.trim_end_matches(']').trim().to_owned();
            // `[url "https://tok@host/"]` carries the URL in the header.
            if section.starts_with("url ") && has_userinfo(&section) {
                return Some(section);
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let in_remote = section.starts_with("remote ");
        let in_url = section.starts_with("url ");
        let carries_url = (in_remote && (key == "url" || key == "pushurl"))
            || (in_url && (key == "insteadof" || key == "pushinsteadof"));
        if carries_url && has_userinfo(value.trim()) {
            return Some(section.clone());
        }
    }
    None
}

fn has_userinfo(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let scheme = scheme.rsplit(['"', ' ']).next().unwrap_or(scheme);
    let authority = rest.split(['/', '"']).next().unwrap_or("");
    let Some((userinfo, _)) = authority.rsplit_once('@') else {
        return false;
    };
    let web = scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https");
    web || userinfo.contains(':')
}

fn hash_shares(shares: &[Share]) -> String {
    let mut text = String::new();
    for share in shares {
        let _ = writeln!(
            text,
            "{}\0{}\0{}",
            share.guest.display(),
            share.source.display(),
            share.mode.tag()
        );
    }
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sandbox::masks::testing::scratch_dir;
    use crate::agent::sandbox::profile::NetworkMode;

    /// A main checkout with one session worktree and a common git directory,
    /// like the ones `git worktree add` makes.
    struct Fixture {
        root: PathBuf,
        tree: PathBuf,
        protected: Protected,
    }

    fn fixture(name: &str) -> Fixture {
        let root = scratch_dir(name).canonicalize().unwrap();
        let tree = root.join(".robi/worktrees/0193ab12");
        let git = root.join(".git");
        let gitdir = git.join("worktrees/0193ab12");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        std::fs::write(git.join("config"), "[core]\n\tbare = false\n").unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join(".robi/microvm")).unwrap();
        Fixture {
            protected: Protected {
                home: home.clone(),
                microvm_state: home.join(".robi/microvm"),
            },
            root,
            tree,
        }
    }

    fn profile(fx: &Fixture) -> Profile {
        Profile {
            sandboxed: true,
            write: WriteAccess::ReadWrite,
            workspace: fx.tree.clone(),
            workspace_floor: false,
            home: fx.protected.home.clone(),
            temp_dir: PathBuf::from("/tmp/robi-call"),
            cwd: fx.tree.clone(),
            network: NetworkMode::Deny,
            env: Vec::new(),
            toolchain_reads: Vec::new(),
            wide_reads: Vec::new(),
            wide_writes: Vec::new(),
            extra_writes: Vec::new(),
            protected_read_files: Vec::new(),
            protected_write_files: Vec::new(),
            protected_read_dirs: Vec::new(),
            protected_write_dirs: Vec::new(),
            deny_reads: Vec::new(),
            deny_writes: Vec::new(),
            hide_patterns: Vec::new(),
        }
    }

    fn build(fx: &Fixture, profile: &Profile) -> Result<ShareTable, Refusal> {
        ShareTable::build(profile, &fx.protected)
    }

    fn guests(table: &ShareTable) -> Vec<(String, ShareMode)> {
        table
            .shares()
            .iter()
            .map(|share| (share.guest.display().to_string(), share.mode))
            .collect()
    }

    #[test]
    fn a_worktree_shares_its_tree_and_the_common_git_dir_read_only() {
        let fx = fixture("microvm-shares-basic");
        let table = build(&fx, &profile(&fx)).unwrap();
        let git = fx.root.join(".git").display().to_string();
        assert_eq!(
            guests(&table),
            vec![
                (git, ShareMode::ReadOnly),
                ("/workspace".to_owned(), ShareMode::ReadWrite),
            ]
        );
        // Nothing else under the main checkout is exported.
        assert!(table.shares().iter().all(|share| !share
            .source
            .starts_with(fx.root.join(".robi/worktrees/other"))));
    }

    /// Plan mode in a worktree: the tree read-only, and `.robi/plans` writable
    /// inside it. The writable directory is the session's own, which is the path
    /// the tool description promises, so `mkdir -p .robi/plans` from `cwd` lands
    /// on the one share that accepts writes.
    #[test]
    fn plan_mode_writes_the_trees_own_plans_directory() {
        // Its own scratch directory: `fixture` clears the one it is given, and
        // two tests sharing a name race when they run in parallel.
        let fx = fixture("microvm-shares-plan-dir");
        let plans = fx.tree.join(".robi/plans");
        std::fs::create_dir_all(&plans).unwrap();
        let mut plan = profile(&fx);
        plan.write = WriteAccess::ReadOnly;
        plan.extra_writes = vec![plans.clone()];
        let table = build(&fx, &plan).unwrap();
        let shares: Vec<(String, ShareMode)> = table
            .shares()
            .iter()
            .map(|share| (share.source.display().to_string(), share.mode))
            .collect();
        assert!(
            shares.contains(&(plans.display().to_string(), ShareMode::ReadWrite)),
            "{shares:?}"
        );
        // Exported at the guest path the tree gives it, so `cwd`-relative writes
        // reach it.
        let guest = table
            .shares()
            .iter()
            .find(|share| share.source == plans)
            .map(|share| share.guest.display().to_string());
        assert_eq!(guest.as_deref(), Some("/workspace/.robi/plans"));
    }

    #[test]
    fn a_root_session_is_refused() {
        let fx = fixture("microvm-shares-root");
        let mut root = profile(&fx);
        root.workspace = fx.root.clone();
        root.workspace_floor = true;
        assert_eq!(build(&fx, &root), Err(Refusal::RootSession));
        // A floor inside the tree is the same refusal, wherever the tree is.
        let mut floor = profile(&fx);
        floor.workspace_floor = true;
        assert_eq!(build(&fx, &floor), Err(Refusal::RootSession));
    }

    #[test]
    fn a_read_only_session_shares_the_tree_read_only() {
        let fx = fixture("microvm-shares-ro");
        let mut ask = profile(&fx);
        ask.write = WriteAccess::ReadOnly;
        let table = build(&fx, &ask).unwrap();
        assert!(table
            .shares()
            .iter()
            .all(|share| share.mode == ShareMode::ReadOnly));
    }

    #[test]
    fn plan_mode_nests_a_writable_directory_in_the_read_only_tree() {
        let fx = fixture("microvm-shares-plan");
        let plans = fx.tree.join(".robi/plans");
        std::fs::create_dir_all(&plans).unwrap();
        let mut plan = profile(&fx);
        plan.write = WriteAccess::ReadOnly;
        plan.extra_writes = vec![plans];
        let table = build(&fx, &plan).unwrap();
        let nested = table
            .shares()
            .iter()
            .find(|share| share.guest == Path::new("/workspace/.robi/plans"))
            .expect("the plans share");
        assert_eq!(nested.mode, ShareMode::ReadWrite);
        let tree = table
            .shares()
            .iter()
            .find(|share| share.guest == Path::new("/workspace"))
            .unwrap();
        assert_eq!(tree.mode, ShareMode::ReadOnly);
    }

    #[test]
    fn a_grant_outside_the_tree_keeps_its_host_path() {
        let fx = fixture("microvm-shares-grant");
        let other = fx.root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let mut grant = profile(&fx);
        grant.wide_reads = vec![other.clone()];
        let table = build(&fx, &grant).unwrap();
        let share = table
            .shares()
            .iter()
            .find(|share| share.source == other)
            .unwrap();
        assert_eq!(share.guest, other);
        assert_eq!(share.mode, ShareMode::ReadOnly);
    }

    #[test]
    fn a_symlinked_grant_is_shared_as_its_target() {
        let fx = fixture("microvm-shares-symlink");
        let real = fx.root.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = fx.root.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let mut grant = profile(&fx);
        grant.wide_reads = vec![link];
        let table = build(&fx, &grant).unwrap();
        assert!(table.shares().iter().any(|share| share.source == real));
        assert!(table
            .shares()
            .iter()
            .all(|share| share.source.file_name().is_none_or(|name| name != "link")));
    }

    #[test]
    fn a_share_that_contains_home_or_root_is_refused() {
        let fx = fixture("microvm-shares-home");
        for ancestor in [fx.protected.home.clone(), PathBuf::from("/")] {
            let mut grant = profile(&fx);
            grant.wide_reads = vec![ancestor.clone()];
            let refusal = build(&fx, &grant).unwrap_err();
            assert!(
                matches!(refusal, Refusal::ProtectedAncestor(ref source, _) if *source == ancestor.canonicalize().unwrap()),
                "{ancestor:?}: {refusal:?}"
            );
        }
    }

    #[test]
    fn a_share_that_equals_or_contains_a_credential_dir_is_refused() {
        let fx = fixture("microvm-shares-creds");
        let ssh = fx.protected.home.join(".ssh");
        let mut grant = profile(&fx);
        grant.protected_read_dirs = vec![ssh.clone()];
        assert!(matches!(
            build(&fx, &grant),
            Err(Refusal::ProtectedAncestor(source, _)) if source == ssh.canonicalize().unwrap()
        ));
    }

    #[test]
    fn robi_data_and_microvm_state_are_never_shared() {
        let fx = fixture("microvm-shares-state");
        for path in [
            fx.protected.home.join(".robi"),
            fx.protected.microvm_state.clone(),
        ] {
            let mut grant = profile(&fx);
            grant.protected_write_dirs = vec![path.clone()];
            assert!(
                matches!(build(&fx, &grant), Err(Refusal::ProtectedAncestor(..))),
                "{path:?}"
            );
        }
    }

    #[test]
    fn the_host_docker_socket_directory_is_never_shared() {
        let fx = fixture("microvm-shares-run");
        let mut grant = profile(&fx);
        grant.wide_reads = vec![PathBuf::from("/var/run")];
        assert!(matches!(
            build(&fx, &grant),
            Err(Refusal::ProtectedAncestor(..))
        ));
    }

    #[test]
    fn a_share_that_contains_the_main_checkout_is_refused() {
        let fx = fixture("microvm-shares-main");
        // The parent of the main checkout, which is not home or `/`.
        let parent = fx.root.parent().unwrap().to_path_buf();
        let mut grant = profile(&fx);
        grant.wide_reads = vec![parent.clone()];
        let refusal = build(&fx, &grant).unwrap_err();
        assert!(
            matches!(
                refusal,
                Refusal::ContainsMainCheckout(_) | Refusal::ProtectedAncestor(..)
            ),
            "{refusal:?}"
        );
        // The main checkout itself, too.
        // The fixture's home sits inside the checkout, so either refusal is the
        // right one for the checkout itself.
        let mut grant = profile(&fx);
        grant.wide_reads = vec![fx.root.clone()];
        assert!(matches!(
            build(&fx, &grant),
            Err(Refusal::ContainsMainCheckout(_) | Refusal::ProtectedAncestor(..))
        ));
    }

    #[test]
    fn a_file_grant_is_skipped_not_shared() {
        let fx = fixture("microvm-shares-file");
        let file = fx.root.join("notes.txt");
        std::fs::write(&file, "x").unwrap();
        let mut grant = profile(&fx);
        grant.wide_reads = vec![file.canonicalize().unwrap()];
        let with_file = build(&fx, &grant).unwrap();
        assert!(
            with_file
                .shares()
                .iter()
                .all(|share| !share.source.ends_with("notes.txt")),
            "{:?}",
            guests(&with_file)
        );
        assert_eq!(with_file.hash(), build(&fx, &profile(&fx)).unwrap().hash());
    }

    #[test]
    fn a_file_grant_inside_the_tree_does_not_refuse() {
        // A grant of the tree's `.env`, as an approved read of it makes.
        let fx = fixture("microvm-shares-file-in-tree");
        let file = fx.tree.join(".env");
        if std::fs::write(&file, "SECRET=1").is_err() {
            return;
        }
        let mut grant = profile(&fx);
        grant.protected_read_files = vec![file];
        assert!(build(&fx, &grant).is_ok());
    }

    #[test]
    fn a_floor_file_inside_a_directory_grant_is_refused() {
        let fx = fixture("microvm-shares-floor");
        let other = fx.root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        if std::fs::write(other.join(".env"), "SECRET=1").is_err() {
            // The suite itself runs under a sandbox that forbids the fixture.
            return;
        }
        let mut grant = profile(&fx);
        grant.wide_reads = vec![other.clone()];
        let refusal = build(&fx, &grant).unwrap_err();
        assert!(
            matches!(refusal, Refusal::FloorFileInGrant { ref file, .. } if file.ends_with(".env")),
            "{refusal:?}"
        );
    }

    #[test]
    fn a_floor_file_granted_by_name_outside_the_tree_is_skipped() {
        // The file is not shareable on its own, so the guest does not see it.
        let fx = fixture("microvm-shares-floor-named");
        let other = fx.root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        if std::fs::write(other.join(".env"), "SECRET=1").is_err() {
            return;
        }
        let mut grant = profile(&fx);
        grant.protected_read_files = vec![other.join(".env")];
        let table = build(&fx, &grant).unwrap();
        assert!(table
            .shares()
            .iter()
            .all(|share| !share.source.starts_with(&other)));
    }

    #[test]
    fn a_deny_rule_at_or_under_a_share_is_refused() {
        let fx = fixture("microvm-shares-deny");
        std::fs::create_dir_all(fx.tree.join("secrets")).unwrap();
        let mut denied = profile(&fx);
        denied.deny_reads = vec![fx.tree.join("secrets")];
        assert!(matches!(
            build(&fx, &denied),
            Err(Refusal::DenyInsideShare { .. })
        ));
        let mut denied = profile(&fx);
        denied.deny_writes = vec![fx.tree.clone()];
        assert!(matches!(
            build(&fx, &denied),
            Err(Refusal::DenyInsideShare { .. })
        ));
        // A deny outside every share needs no rule: the path is simply absent.
        let mut denied = profile(&fx);
        denied.deny_reads = vec![fx.root.join(".robi/worktrees/other")];
        assert!(build(&fx, &denied).is_ok());
    }

    #[test]
    fn a_remote_with_credentials_refuses_and_names_the_remote() {
        let fx = fixture("microvm-shares-gitcfg");
        std::fs::write(
            fx.root.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://ada:ghp_abc@github.com/o/r.git\n",
        )
        .unwrap();
        let refusal = build(&fx, &profile(&fx)).unwrap_err();
        assert!(
            matches!(refusal, Refusal::CredentialsInGitConfig { ref remote, .. } if remote.contains("origin")),
            "{refusal:?}"
        );
    }

    #[test]
    fn git_config_userinfo_detection() {
        let token = "[remote \"o\"]\n\turl = https://tok@github.com/o/r\n";
        assert_eq!(
            credentials_in_git_config(token).as_deref(),
            Some("remote \"o\"")
        );
        let ssh_user = "[remote \"o\"]\n\turl = ssh://git@github.com/o/r\n";
        assert_eq!(credentials_in_git_config(ssh_user), None);
        let scp = "[remote \"o\"]\n\turl = git@github.com:o/r.git\n";
        assert_eq!(credentials_in_git_config(scp), None);
        let rewrite = "[url \"https://tok@github.com/\"]\n\tinsteadOf = gh:\n";
        assert!(credentials_in_git_config(rewrite).is_some());
        let instead = "[url \"git@github.com:\"]\n\tinsteadOf = https://u:p@github.com/\n";
        assert!(credentials_in_git_config(instead).is_some());
        let plain = "[remote \"o\"]\n\turl = https://github.com/o/r\n";
        assert_eq!(credentials_in_git_config(plain), None);
    }

    #[test]
    fn a_read_only_share_inside_a_read_write_share_is_refused() {
        let fx = fixture("microvm-shares-nesting");
        let outer = fx.root.join("outer");
        let inner = outer.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let mut grant = profile(&fx);
        grant.wide_writes = vec![outer];
        grant.wide_reads = vec![inner];
        assert!(matches!(
            build(&fx, &grant),
            Err(Refusal::ReadOnlyInReadWrite { .. })
        ));
    }

    #[test]
    fn the_hash_changes_with_grants_denies_and_write_access() {
        let fx = fixture("microvm-shares-hash");
        let other = fx.root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let base = build(&fx, &profile(&fx)).unwrap();
        assert_eq!(base.hash(), build(&fx, &profile(&fx)).unwrap().hash());

        let mut granted = profile(&fx);
        granted.wide_reads = vec![other.clone()];
        assert_ne!(build(&fx, &granted).unwrap().hash(), base.hash());

        let mut writable = profile(&fx);
        writable.wide_writes = vec![other.clone()];
        assert_ne!(
            build(&fx, &writable).unwrap().hash(),
            build(&fx, &granted).unwrap().hash()
        );

        let mut ask = profile(&fx);
        ask.write = WriteAccess::ReadOnly;
        assert_ne!(build(&fx, &ask).unwrap().hash(), base.hash());

        // A deny refuses instead of hashing: the stale profile cannot linger.
        let mut denied = profile(&fx);
        denied.deny_reads = vec![fx.tree.join("x")];
        assert!(build(&fx, &denied).is_err());
    }

    #[test]
    fn the_table_is_sorted_so_grant_order_does_not_matter() {
        let fx = fixture("microvm-shares-order");
        let a = fx.root.join("a");
        let b = fx.root.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let mut one = profile(&fx);
        one.wide_reads = vec![a.clone(), b.clone()];
        let mut two = profile(&fx);
        two.wide_reads = vec![b, a];
        assert_eq!(
            build(&fx, &one).unwrap().hash(),
            build(&fx, &two).unwrap().hash()
        );
    }

    #[test]
    fn main_checkout_is_found_only_for_a_worktree_path() {
        assert_eq!(
            main_checkout(Path::new("/w/app/.robi/worktrees/0193")),
            Some(PathBuf::from("/w/app"))
        );
        assert_eq!(main_checkout(Path::new("/w/app")), None);
        assert_eq!(main_checkout(Path::new("/w/app/src")), None);
    }

    #[test]
    fn rebase_puts_the_tree_at_workspace() {
        let tree = Path::new("/w/app/.robi/worktrees/0193");
        assert_eq!(rebase(tree, tree), PathBuf::from("/workspace"));
        assert_eq!(
            rebase(tree, &tree.join("src")),
            PathBuf::from("/workspace/src")
        );
        assert_eq!(
            rebase(tree, Path::new("/elsewhere")),
            PathBuf::from("/elsewhere")
        );
    }
}
