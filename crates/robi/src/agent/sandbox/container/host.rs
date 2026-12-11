//! The `HostConfig` and mounts one container is created with.
//!
//! Pure construction: no Docker handle, no I/O. Everything here is a function of
//! the resolved [`Config`] and the [`Profile`], which makes the shape testable
//! without a daemon.
//!
//! The security posture is fixed and a settings file cannot widen it. Only the
//! fields the docs call settings-backed vary: runtime, memory, cpus, pid limit,
//! and the network mode.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bollard::models::{
    HostConfig, HostConfigLogConfig, Mount, MountType, RestartPolicy, RestartPolicyNameEnum,
};

use crate::agent::sandbox::{Profile, WriteAccess};

use super::config::Config;

/// Where the workspace appears inside the container.
pub const WORKSPACE: &str = "/workspace";

/// The container user's home. A volume, so the package caches survive.
pub const HOME: &str = "/home/agent";

/// The volumes the caches live on, by suffix, and where they mount.
///
/// A volume holds *inputs*: downloaded crates and wheels. It survives every
/// recreation, which is what makes a reinstall after a recreation cheap.
///
/// Each volume belongs to one workspace: [`cache_volumes`] prefixes the suffix
/// with a hash of the workspace root. A shared home would carry shell history,
/// tool config, and anything a login wrote from one repository's sandbox into
/// every other's, and a shared package cache would let one repository's sandbox
/// plant a crate or a wheel that another repository's build then uses.
pub const CACHE_VOLUMES: &[(&str, &str)] = &[
    ("home", "/home/agent"),
    ("cargo-registry", "/home/agent/.cargo/registry"),
    ("cargo-git", "/home/agent/.cargo/git"),
    ("pip-cache", "/home/agent/.cache/pip"),
    ("uv-cache", "/home/agent/.cache/uv"),
    ("npm-cache", "/home/agent/.npm"),
];

/// The cache volumes for one workspace: `(volume name, target)`.
///
/// Named `robi-<hash>-<suffix>`, where the hash is of the workspace root. A
/// session worktree shares its main checkout's volumes: it is the same
/// repository, and a fresh cache per session would re-download everything.
pub fn cache_volumes(workspace: &Path) -> Vec<(String, &'static str)> {
    let scope = volume_scope(workspace);
    CACHE_VOLUMES
        .iter()
        .map(|(suffix, target)| (format!("robi-{scope}-{suffix}"), *target))
        .collect()
}

/// The first 12 hex characters of the SHA-256 of the workspace root.
///
/// A worktree at `<root>/.robi/worktrees/<id>` hashes as `<root>`.
fn volume_scope(workspace: &Path) -> String {
    use sha2::{Digest, Sha256};
    let root = workspace
        .parent()
        .filter(|parent| parent.ends_with(crate::agent::worktree::paths::WORKTREES_DIR))
        .and_then(|parent| parent.parent())
        .and_then(|robi| robi.parent())
        .unwrap_or(workspace);
    let digest = Sha256::digest(root.as_os_str().as_encoded_bytes());
    digest
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The invoking user's UID.
///
/// `std::process` has no accessor, and the crate has no `nix` dependency, so this
/// is the same hand-rolled `extern "C"` the process launcher uses for `kill`.
pub fn uid() -> u32 {
    #[cfg(unix)]
    unsafe {
        getuid()
    }
    #[cfg(not(unix))]
    0
}

/// The invoking user's GID.
pub fn gid() -> u32 {
    #[cfg(unix)]
    unsafe {
        getgid()
    }
    #[cfg(not(unix))]
    0
}

#[cfg(unix)]
unsafe extern "C" {
    #[link_name = "getuid"]
    fn getuid() -> u32;
    #[link_name = "getgid"]
    fn getgid() -> u32;
}

/// The container serving one session.
///
/// Docker allows only `[a-zA-Z0-9][a-zA-Z0-9_.-]+`, so the UUID's hyphens are the
/// only punctuation and the prefix satisfies the first-character rule.
pub fn container_name(session: &str) -> String {
    format!("robi-agent-{session}")
}

/// The `HostConfig` for the sandbox container.
pub fn host_config(config: &Config, mounts: Vec<Mount>) -> HostConfig {
    HostConfig {
        runtime: Some(config.runtime.clone()),
        memory: Some(config.memory_bytes()),
        // Swap is pinned to the memory limit, so the container cannot borrow its
        // way past it.
        memory_swap: Some(config.memory_bytes()),
        nano_cpus: Some(config.nano_cpus()),
        pids_limit: Some(i64::from(config.pids_limit)),
        // The model's commands run as the host user, so they hold no effective
        // capability whatever the bounding set says: a non-root process only gains
        // one through a setuid binary or file capabilities, and
        // `no-new-privileges` blocks both.
        cap_drop: Some(vec!["ALL".to_owned()]),
        // `CHOWN` is back for one reason: Docker creates a named volume owned by
        // root, and the container runs as the host user. The one-time setup exec
        // runs as root and needs this to hand the volume over, and `cap_drop: ALL`
        // would otherwise take it away. A non-root exec never holds it effectively.
        cap_add: Some(vec!["CHOWN".to_owned()]),
        security_opt: Some(vec!["no-new-privileges:true".to_owned()]),
        // Writable on purpose: `pip install` lands in the container's own overlay
        // layer, which is what lets a later command in the same session use it.
        // The image is untouched and the layer dies with the container.
        readonly_rootfs: Some(false),
        // `none` unless the workspace declared a service. A declared service
        // network is attached after start; an approved egress call is connected
        // for its own duration and disconnected afterwards.
        network_mode: Some(config.network_mode().to_owned()),
        // Reaps the orphans an exec leaves behind.
        init: Some(true),
        tmpfs: Some(HashMap::from([(
            "/tmp".to_owned(),
            "rw,nosuid,size=1g".to_owned(),
        )])),
        // The stream is the record. The daemon keeps no second copy, and a
        // long-lived container does not grow one.
        log_config: Some(HostConfigLogConfig {
            typ: Some("none".to_owned()),
            config: None,
        }),
        restart_policy: Some(RestartPolicy {
            name: Some(RestartPolicyNameEnum::NO),
            maximum_retry_count: None,
        }),
        mounts: Some(mounts),
        ..Default::default()
    }
}

/// How strongly a mount closes its target. Two mounts at one target are not
/// allowed by Docker, so the stronger one is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// The workspace, `.git`, and grants. Among equals the later one wins, so an
    /// explicit write grant on `.git` beats the `.git` lock, as under `bwrap`.
    Open,
    /// A session write deny: the path stays readable.
    ReadOnly,
    /// A session read deny, a floor file, or a credential directory.
    Hidden,
}

/// The mounts for one container.
///
/// A container starts from the image, so anything the profile does not name is
/// already absent: a deny outside every mount needs no rule.
///
/// The mount table is fixed when the container is created, and the caller
/// recreates the container when this function's result changes. That is what
/// makes everything here follow the profile: the write mode, grants, denies, and
/// the floor.
pub fn mounts(profile: &Profile, masks: &[PathBuf]) -> Vec<Mount> {
    let workspace = &profile.workspace;
    let writable = profile.write == WriteAccess::ReadWrite;
    let mut ranked: Vec<(Rank, Mount)> = vec![(Rank::Open, bind(workspace, WORKSPACE, writable))];
    // The trees a later deny or mask must be inside to need a mount at all.
    let mut roots: Vec<PathBuf> = vec![workspace.clone()];

    // `.git` stays readable and write-denied, so `git status` works and a commit
    // does not. A nested mount over the workspace: the longer destination wins.
    let git = workspace.join(".git");
    if git.is_dir() {
        ranked.push((Rank::Open, bind(&git, "/workspace/.git", false)));
    } else if git.is_file() {
        // A linked worktree: `.git` is a `gitdir:` line naming a host path
        // under the main checkout's `.git`. Mount that directory read-only at
        // the same path, so the pointer resolves and `git status` works here
        // as it does on the host. Writes stay refused, as in the root.
        ranked.push((Rank::Open, bind(&git, "/workspace/.git", false)));
        if let Some(common) = linked_git_dir(&git) {
            if !common.starts_with(workspace) {
                ranked.push((Rank::Open, bind(&common, &common.to_string_lossy(), false)));
                roots.push(common);
            }
        }
    }

    // Paths the profile opened explicitly. Inside the workspace they are rebased
    // under `/workspace`; outside it they keep their host path so a command that
    // names one still resolves. A session deny wins over a grant, as it does
    // under Seatbelt and `bwrap`: a grant inside a read deny is not mounted, and
    // one inside a write deny is mounted read-only.
    for grant in grants(profile) {
        if profile
            .deny_reads
            .iter()
            .any(|deny| grant.path.starts_with(deny))
        {
            continue;
        }
        let denied_write = profile
            .deny_writes
            .iter()
            .any(|deny| grant.path.starts_with(deny));
        let target = target_for(workspace, &grant.path);
        ranked.push((
            Rank::Open,
            bind(
                &grant.path,
                &target.to_string_lossy(),
                grant.writable && !denied_write,
            ),
        ));
        if !grant.path.starts_with(workspace) {
            roots.push(grant.path);
        }
    }
    let mounted = |path: &Path| roots.iter().any(|root| path.starts_with(root));
    // Directories hidden whole. Anything below one needs no mount of its own: a
    // nested mask would only leave its mount point, and with it the file's name,
    // in the empty tmpfs.
    let hidden_dirs: Vec<&PathBuf> = profile
        .deny_reads
        .iter()
        .chain(masks)
        .filter(|path| path.is_dir() && mounted(path) && *path != workspace)
        .collect();
    let under_hidden = |path: &Path| {
        hidden_dirs
            .iter()
            .any(|dir| path != dir.as_path() && path.starts_with(dir))
    };

    // Session write denies: the path is bound read-only over itself. Only a path
    // that exists: a target that is missing would make Docker create it in the
    // user's directory.
    for path in &profile.deny_writes {
        if path.exists() && mounted(path) && path != workspace && !under_hidden(path) {
            let target = target_for(workspace, path);
            ranked.push((Rank::ReadOnly, bind(path, &target.to_string_lossy(), false)));
        }
    }

    // Session read denies, other sessions' worktrees among them, then the floor
    // and the credential directories. A file goes behind `/dev/null`; a
    // directory behind an empty read-only tmpfs.
    for path in profile.deny_reads.iter().chain(masks) {
        if path.exists() && mounted(path) && path != workspace && !under_hidden(path) {
            ranked.push((Rank::Hidden, hide(workspace, path)));
        }
    }

    let mut mounts = strongest_per_target(ranked);

    // The cache volumes, last so the nested paths sit on top of the home volume.
    for (volume, target) in cache_volumes(workspace) {
        mounts.push(volume_mount(&volume, target));
    }

    mounts
}

/// One mount per target: the highest [`Rank`], and the later of two equals.
/// The order of first appearance is kept, so the table reads like the profile.
fn strongest_per_target(ranked: Vec<(Rank, Mount)>) -> Vec<Mount> {
    let mut kept: Vec<(Rank, Mount)> = Vec::new();
    for (rank, mount) in ranked {
        match kept
            .iter_mut()
            .find(|(_, existing)| existing.target == mount.target)
        {
            Some(slot) if rank >= slot.0 => *slot = (rank, mount),
            Some(_) => {}
            None => kept.push((rank, mount)),
        }
    }
    kept.into_iter().map(|(_, mount)| mount).collect()
}

/// The main repository's git directory for a linked worktree whose `.git` is
/// the file at `dot_git`.
///
/// The file holds `gitdir: <path>`, the tree's own directory under
/// `<common>/worktrees/<name>`; that directory's `commondir` file holds the
/// path to `<common>`, usually `../..`. Mounting `<common>` covers both. None
/// when the file is not a pointer or the directories are missing.
pub fn linked_git_dir(dot_git: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dot_git).ok()?;
    let pointer = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?;
    let base = dot_git.parent()?;
    let gitdir = base.join(pointer.trim());
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(relative) => gitdir.join(relative.trim()),
        Err(_) => gitdir,
    };
    let common = std::fs::canonicalize(common).ok()?;
    common.is_dir().then_some(common)
}

/// A path the profile opened for read or write.
pub struct Grant {
    pub path: PathBuf,
    pub writable: bool,
}

/// The explicit grants in the profile, deduplicated.
///
/// A write grant also opens the path for read, so it is emitted once. In a
/// read-only session a write grant is mounted read-only, except Plan mode's
/// `extra_writes`.
pub fn grants(profile: &Profile) -> Vec<Grant> {
    let mut grants: Vec<Grant> = Vec::new();
    let mut push = |path: &PathBuf, writable: bool| {
        if !path.exists() {
            return;
        }
        if let Some(existing) = grants.iter_mut().find(|grant| &grant.path == path) {
            // A write grant is the stronger of the two.
            existing.writable |= writable;
            return;
        }
        grants.push(Grant {
            path: path.clone(),
            writable,
        });
    };
    // Plan mode's one writable directory stays writable in a read-only session.
    // Every other write grant follows the session's write mode, as under `bwrap`.
    let writable = profile.write == WriteAccess::ReadWrite;
    for path in &profile.extra_writes {
        push(path, true);
    }
    for path in &profile.wide_writes {
        push(path, writable);
    }
    for path in &profile.protected_write_files {
        push(path, writable);
    }
    for path in &profile.protected_write_dirs {
        push(path, writable);
    }
    for path in &profile.wide_reads {
        push(path, false);
    }
    for path in &profile.protected_read_files {
        push(path, false);
    }
    for path in &profile.protected_read_dirs {
        push(path, false);
    }
    grants
}

/// Rebase a host path to where the container sees it.
///
/// The workspace itself rebases to exactly `/workspace`: `join("")` would produce
/// `/workspace/`, which Docker accepts but is the wrong string to hand a model or
/// put in a mount table.
pub fn target_for(workspace: &Path, path: &Path) -> PathBuf {
    match path.strip_prefix(workspace) {
        Ok(relative) if relative.as_os_str().is_empty() => PathBuf::from(WORKSPACE),
        Ok(relative) => Path::new(WORKSPACE).join(relative),
        Err(_) => path.to_path_buf(),
    }
}

fn bind(source: &Path, target: &str, writable: bool) -> Mount {
    Mount {
        typ: Some(MountType::BIND),
        source: Some(source.to_string_lossy().into_owned()),
        target: Some(target.to_owned()),
        read_only: Some(!writable),
        ..Default::default()
    }
}

/// Hide one path: a file behind a read-only `/dev/null`, a directory behind an
/// empty read-only tmpfs.
///
/// This is how a container hides a path without deleting it. Read-only, so a
/// command cannot write into the hidden directory either.
fn hide(workspace: &Path, path: &Path) -> Mount {
    let target = Some(target_for(workspace, path).to_string_lossy().into_owned());
    if path.is_dir() {
        Mount {
            typ: Some(MountType::TMPFS),
            target,
            read_only: Some(true),
            ..Default::default()
        }
    } else {
        Mount {
            typ: Some(MountType::BIND),
            source: Some("/dev/null".to_owned()),
            target,
            read_only: Some(true),
            ..Default::default()
        }
    }
}

fn volume_mount(volume: &str, target: &str) -> Mount {
    Mount {
        typ: Some(MountType::VOLUME),
        source: Some(volume.to_owned()),
        target: Some(target.to_owned()),
        read_only: Some(false),
        ..Default::default()
    }
}

/// The environment the container starts with, and every command inherits.
///
/// The host environment is never copied. `PATH` is absent on purpose: the image
/// sets it in its own `ENV`, Docker applies that to `run` and `exec`, and a
/// tool belongs in the image rather than in a mounted host tree.
pub fn base_env() -> Vec<(String, String)> {
    let env = vec![
        ("HOME".to_owned(), HOME.to_owned()),
        ("USER".to_owned(), "agent".to_owned()),
        ("LOGNAME".to_owned(), "agent".to_owned()),
        ("CARGO_HOME".to_owned(), format!("{HOME}/.cargo")),
        ("RUSTUP_HOME".to_owned(), "/usr/local/rustup".to_owned()),
        ("TMPDIR".to_owned(), "/tmp".to_owned()),
        ("XDG_CACHE_HOME".to_owned(), format!("{HOME}/.cache")),
        ("PIP_CACHE_DIR".to_owned(), format!("{HOME}/.cache/pip")),
        ("UV_CACHE_DIR".to_owned(), format!("{HOME}/.cache/uv")),
        ("npm_config_cache".to_owned(), format!("{HOME}/.npm")),
        // Git must not read the user's config: the file is not mounted, and
        // without this a `git` that resolves the path fails instead of ignoring it.
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ("GIT_CONFIG_SYSTEM".to_owned(), "/dev/null".to_owned()),
        ("LANG".to_owned(), "C.UTF-8".to_owned()),
    ];
    env
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sandbox::container::config::Service;
    use crate::agent::sandbox::masks::testing::scratch_dir;
    use crate::agent::sandbox::profile::{NetworkMode, WriteAccess};

    fn profile(root: &Path) -> Profile {
        Profile {
            sandboxed: true,
            write: WriteAccess::ReadWrite,
            workspace: root.to_path_buf(),
            workspace_floor: true,
            home: PathBuf::from("/home/ada"),
            temp_dir: PathBuf::from("/tmp/robi-call"),
            cwd: root.to_path_buf(),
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

    fn targets(mounts: &[Mount]) -> Vec<String> {
        let mut targets: Vec<String> = mounts
            .iter()
            .filter_map(|mount| mount.target.clone())
            .collect();
        targets.sort();
        targets
    }

    #[test]
    fn the_workspace_is_mounted_at_its_container_path() {
        let root = Path::new("/work/app");
        let mounts = mounts(&profile(root), &[]);
        let workspace = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some(WORKSPACE))
            .expect("workspace mount");
        assert_eq!(workspace.source.as_deref(), Some("/work/app"));
        assert_eq!(workspace.read_only, Some(false));
    }

    #[test]
    fn a_root_session_sees_an_empty_worktree_directory() {
        let root = scratch_dir("host-worktrees-");
        let worktrees = root.join(".robi/worktrees");
        std::fs::create_dir_all(worktrees.join("0193ab12")).unwrap();
        let mut profile = profile(&root);
        profile.deny_reads = vec![worktrees.clone()];
        let mounts = mounts(&profile, &[]);
        let hidden = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some("/workspace/.robi/worktrees"))
            .expect("a tmpfs over the worktrees");
        assert_eq!(hidden.typ, Some(MountType::TMPFS));

        // Not denied (a worktree session's own profile): nothing is hidden.
        let open = super::mounts(&self::profile(&root), &[]);
        assert!(!targets(&open).contains(&"/workspace/.robi/worktrees".to_owned()));
    }

    #[test]
    fn a_read_only_profile_mounts_the_workspace_read_only() {
        let root = Path::new("/work/app");
        let mut profile = profile(root);
        profile.write = WriteAccess::ReadOnly;
        let mounts = mounts(&profile, &[]);
        let workspace = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some(WORKSPACE))
            .expect("workspace mount");
        assert_eq!(workspace.read_only, Some(true));
    }

    #[test]
    fn a_write_mode_switch_changes_the_mount_table() {
        // The caller recreates the container when the table changes, so Ask and
        // Plan get a read-only workspace even in a session that started in Agent.
        let root = Path::new("/work/app");
        let mut read_only = profile(root);
        read_only.write = WriteAccess::ReadOnly;
        assert_ne!(mounts(&profile(root), &[]), mounts(&read_only, &[]));
    }

    #[test]
    fn a_write_grant_is_read_only_in_a_read_only_session_except_plans() {
        let root = scratch_dir("host-ro-grants-");
        let shared = root.join("shared");
        let plans = root.join(".robi/plans");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::create_dir_all(&plans).unwrap();
        let mut profile = profile(&root);
        profile.write = WriteAccess::ReadOnly;
        profile.wide_writes = vec![shared.clone()];
        profile.extra_writes = vec![plans.clone()];
        let mounts = mounts(&profile, &[]);
        let mode = |target: &str| {
            mounts
                .iter()
                .find(|mount| mount.target.as_deref() == Some(target))
                .and_then(|mount| mount.read_only)
        };
        assert_eq!(mode("/workspace/shared"), Some(true));
        assert_eq!(mode("/workspace/.robi/plans"), Some(false));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_read_deny_inside_the_workspace_is_hidden() {
        let root = scratch_dir("host-deny-read-");
        std::fs::create_dir_all(root.join("private")).unwrap();
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        let mut profile = profile(&root);
        profile.deny_reads = vec![root.join("private"), root.join("notes.txt")];
        let mounts = mounts(&profile, &[]);
        let dir = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some("/workspace/private"))
            .expect("the denied directory is hidden");
        assert_eq!(dir.typ, Some(MountType::TMPFS));
        assert_eq!(dir.read_only, Some(true));
        let file = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some("/workspace/notes.txt"))
            .expect("the denied file is hidden");
        assert_eq!(file.source.as_deref(), Some("/dev/null"));
        assert_eq!(file.read_only, Some(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_write_deny_inside_the_workspace_is_read_only() {
        let root = scratch_dir("host-deny-write-");
        std::fs::create_dir_all(root.join("fixtures")).unwrap();
        let mut profile = profile(&root);
        profile.deny_writes = vec![root.join("fixtures")];
        let mounts = mounts(&profile, &[]);
        let fixtures = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some("/workspace/fixtures"))
            .expect("the write deny is mounted");
        assert_eq!(fixtures.typ, Some(MountType::BIND));
        assert_eq!(fixtures.source.as_deref(), root.join("fixtures").to_str());
        assert_eq!(fixtures.read_only, Some(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_deny_wins_over_a_grant_at_the_same_path() {
        let root = scratch_dir("host-deny-grant-");
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let workspace = root.join("app");
        std::fs::create_dir_all(workspace.join("both")).unwrap();
        let mut profile = profile(&workspace);
        profile.wide_writes = vec![workspace.join("both"), outside.clone()];
        profile.deny_reads = vec![workspace.join("both")];
        profile.deny_writes = vec![outside.clone()];
        let mounts = mounts(&profile, &[]);
        let both: Vec<&Mount> = mounts
            .iter()
            .filter(|mount| mount.target.as_deref() == Some("/workspace/both"))
            .collect();
        assert_eq!(both.len(), 1, "one mount per target: {both:?}");
        assert_eq!(both[0].typ, Some(MountType::TMPFS));
        let outside_mounts: Vec<&Mount> = mounts
            .iter()
            .filter(|mount| mount.target.as_deref() == outside.to_str())
            .collect();
        assert_eq!(outside_mounts.len(), 1, "{outside_mounts:?}");
        assert_eq!(outside_mounts[0].read_only, Some(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_grant_inside_a_read_deny_is_not_mounted() {
        let root = scratch_dir("host-deny-parent-");
        let denied = root.join("denied");
        std::fs::create_dir_all(denied.join("sub")).unwrap();
        let workspace = root.join("app");
        std::fs::create_dir_all(&workspace).unwrap();
        let mut profile = profile(&workspace);
        profile.wide_reads = vec![denied.join("sub")];
        profile.deny_reads = vec![denied.clone()];
        let mounts = mounts(&profile, &[]);
        assert!(!mounts
            .iter()
            .any(|mount| mount.source.as_deref() == denied.join("sub").to_str()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_deny_outside_every_mount_adds_nothing() {
        let root = scratch_dir("host-deny-outside-");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let workspace = root.join("app");
        std::fs::create_dir_all(&workspace).unwrap();
        let mut profile = profile(&workspace);
        profile.deny_reads = vec![elsewhere.clone()];
        let mounts = mounts(&profile, &[]);
        assert!(!mounts
            .iter()
            .any(|mount| mount.target.as_deref() == elsewhere.to_str()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_hidden_credential_directory_is_an_empty_read_only_tmpfs() {
        let root = scratch_dir("host-cred-");
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let workspace = root.join("app");
        std::fs::create_dir_all(&workspace).unwrap();
        let mut profile = profile(&workspace);
        profile.home = home.clone();
        profile.wide_reads = vec![home.clone()];
        let ssh = home.join(".ssh");
        let mounts = mounts(&profile, std::slice::from_ref(&ssh));
        let hidden = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == ssh.to_str())
            .expect("~/.ssh is hidden inside the grant of ~");
        assert_eq!(hidden.typ, Some(MountType::TMPFS));
        assert_eq!(hidden.read_only, Some(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_is_mounted_inside_a_hidden_directory() {
        let root = scratch_dir("host-nested-hidden-");
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(home.join(".ssh/id_ed25519"), "key").unwrap();
        let workspace = root.join("app");
        std::fs::create_dir_all(&workspace).unwrap();
        let mut profile = profile(&workspace);
        profile.home = home.clone();
        profile.wide_reads = vec![home.clone()];
        let key = home.join(".ssh/id_ed25519");
        let mounts = mounts(&profile, &[key.clone(), home.join(".ssh")]);
        // A mask inside the hidden `.ssh` would leave the key's name visible as
        // an empty mount point.
        assert!(!mounts
            .iter()
            .any(|mount| mount.target.as_deref() == key.to_str()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_volumes_are_per_workspace_and_shared_with_its_worktrees() {
        let one = cache_volumes(Path::new("/work/app"));
        let other = cache_volumes(Path::new("/work/other"));
        let tree = cache_volumes(Path::new("/work/app/.robi/worktrees/0193ab12"));
        assert_ne!(one, other);
        assert_eq!(one, tree);
        for (name, _) in &one {
            assert!(name.starts_with("robi-"), "{name}");
            assert!(name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-')));
        }
        // No volume is named for every workspace at once.
        assert!(!one.iter().any(|(name, _)| name == "agent_home"));
    }

    #[test]
    fn a_grant_inside_the_workspace_is_rebased() {
        let root = scratch_dir("host-");
        std::fs::create_dir_all(root.join(".robi/plans")).unwrap();
        let mut profile = profile(&root);
        profile.write = WriteAccess::ReadOnly;
        profile.extra_writes = vec![root.join(".robi/plans")];

        let mounts = mounts(&profile, &[]);
        let plans = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some("/workspace/.robi/plans"))
            .expect("rebased grant");
        assert_eq!(plans.read_only, Some(false));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_grant_outside_the_workspace_keeps_its_host_path() {
        let root = scratch_dir("host-out-");
        std::fs::create_dir_all(&root).unwrap();
        let shared = root.join("shared");
        std::fs::create_dir_all(&shared).unwrap();
        let workspace = root.join("app");
        std::fs::create_dir_all(&workspace).unwrap();

        let mut profile = profile(&workspace);
        profile.wide_reads = vec![shared.clone()];
        let mounts = mounts(&profile, &[]);
        let mount = mounts
            .iter()
            .find(|mount| mount.source.as_deref() == Some(shared.to_str().unwrap()))
            .expect("outside grant");
        assert_eq!(mount.target.as_deref(), Some(shared.to_str().unwrap()));
        assert_eq!(mount.read_only, Some(true));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_floor_hides_a_file_behind_dev_null() {
        let root = scratch_dir("host-floor-");
        std::fs::write(root.join("cert.pem"), "x").unwrap();
        let masks = vec![root.join("cert.pem")];
        let mounts = mounts(&profile(&root), &masks);
        let masked = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some("/workspace/cert.pem"))
            .expect("floor mount");
        assert_eq!(masked.source.as_deref(), Some("/dev/null"));
        assert_eq!(masked.read_only, Some(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn git_is_mounted_read_only_inside_a_writable_workspace() {
        let root = scratch_dir("host-git-");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let mounts = mounts(&profile(&root), &[]);
        let git = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some("/workspace/.git"))
            .expect("git mount");
        assert_eq!(git.read_only, Some(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_linked_worktree_mounts_the_main_git_dir_read_only_at_its_host_path() {
        let root = std::fs::canonicalize(scratch_dir("host-linked-")).unwrap();
        let common = root.join("repo/.git");
        let own = common.join("worktrees/tree");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("commondir"), "../..\n").unwrap();
        let tree = root.join("repo/.robi/worktrees/tree");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();

        let mounts = mounts(&profile(&tree), &[]);
        let pointer = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some("/workspace/.git"))
            .expect("the .git file is mounted");
        assert_eq!(pointer.read_only, Some(true));
        let main = mounts
            .iter()
            .find(|mount| mount.target.as_deref() == Some(common.to_str().unwrap()))
            .expect("the main git dir is mounted at its host path");
        assert_eq!(main.source.as_deref(), Some(common.to_str().unwrap()));
        assert_eq!(main.read_only, Some(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_dot_git_file_that_is_not_a_pointer_mounts_nothing_more() {
        let root = scratch_dir("host-not-pointer-");
        std::fs::write(root.join(".git"), "nonsense\n").unwrap();
        assert_eq!(linked_git_dir(&root.join(".git")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_cache_volumes_are_mounted() {
        let mounts = mounts(&profile(Path::new("/work/app")), &[]);
        let mounted = targets(&mounts);
        for (_, target) in CACHE_VOLUMES {
            assert!(mounted.contains(&(*target).to_owned()), "missing {target}");
        }
    }

    #[test]
    fn the_security_posture_is_fixed() {
        let config = Config::default();
        let host = host_config(&config, Vec::new());
        assert_eq!(host.cap_drop, Some(vec!["ALL".to_owned()]));
        // Granted back so the one-time `chown` of the volume roots can run as root.
        // A non-root exec gains nothing from it: `no-new-privileges` blocks setuid
        // and file capabilities.
        assert_eq!(host.cap_add, Some(vec!["CHOWN".to_owned()]));
        assert_eq!(
            host.security_opt,
            Some(vec!["no-new-privileges:true".to_owned()])
        );
        assert_eq!(host.network_mode.as_deref(), Some("none"));
        assert_eq!(host.init, Some(true));
        // Writable so `pip install` works; the layer dies with the container.
        assert_eq!(host.readonly_rootfs, Some(false));
    }

    #[test]
    fn the_settings_backed_fields_come_from_the_config() {
        let config = Config {
            runtime: "runsc".to_owned(),
            memory_mb: 8192,
            cpus: 4,
            pids_limit: 1024,
            ..Config::default()
        };
        let host = host_config(&config, Vec::new());
        assert_eq!(host.runtime.as_deref(), Some("runsc"));
        assert_eq!(host.memory, Some(8192 * 1024 * 1024));
        assert_eq!(host.memory_swap, host.memory);
        assert_eq!(host.nano_cpus, Some(4_000_000_000));
        assert_eq!(host.pids_limit, Some(1024));
    }

    #[test]
    fn a_declared_service_does_not_open_the_default_bridge() {
        let config = Config {
            services: vec![Service {
                name: "postgres".to_owned(),
                port: 5432,
            }],
            ..Config::default()
        };
        let host = host_config(&config, Vec::new());
        // Attached with `connect_network` at start, so declaring a database does
        // not also hand the container outbound egress through the default bridge.
        assert_eq!(host.network_mode.as_deref(), Some("none"));
    }

    #[test]
    fn the_global_toggle_opens_the_default_bridge() {
        let config = Config {
            network_open: true,
            ..Config::default()
        };
        let host = host_config(&config, Vec::new());
        assert_eq!(host.network_mode.as_deref(), Some("bridge"));
    }

    #[test]
    fn a_sandboxed_network_means_no_interface() {
        let host = host_config(&Config::default(), Vec::new());
        assert_eq!(host.network_mode.as_deref(), Some("none"));
        // Nothing a settings file can do adds a host gateway entry.
        assert!(host.extra_hosts.is_none());
    }

    #[test]
    fn the_container_name_is_a_legal_docker_name() {
        let name = container_name("0190f3f2-1111-7222-8333-444455556666");
        assert!(name.starts_with("robi-agent-0"));
        assert!(name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-')));
    }

    #[test]
    fn the_environment_does_not_inherit_the_host() {
        let env: HashMap<String, String> = base_env().into_iter().collect();
        assert_eq!(env.get("HOME").map(String::as_str), Some(HOME));
        assert_eq!(env.get("TMPDIR").map(String::as_str), Some("/tmp"));
        assert!(!env.contains_key("PATH_HOST"));
        // The image's `ENV PATH` applies; the host's does not, and neither does
        // a copy of the image's written into the exec.
        assert!(!env.contains_key("PATH"));
    }
}
