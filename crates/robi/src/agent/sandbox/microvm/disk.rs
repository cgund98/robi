//! Everything Robi keeps for the mechanism, under `~/.robi/microvm/`.
//!
//! ```text
//! ~/.robi/microvm/
//!   runtime/                  msb, libkrunfw, runtime.sha256, the env-scrubbing wrapper
//!   msb/                      microsandbox's own home (MSB_HOME): configs, OCI cache, logs
//!   workspaces/<hash>/        one per main checkout
//!     docker.seed.img         the last cleanly stopped session's docker disk
//!     home.seed.img           the same for /root
//!   sessions/<session-id>/
//!     docker.img              this session's /var/lib/docker
//!     home.img                this session's /root
//!     run.pid                 Robi's pid and the sandbox name, for the orphan sweep
//! ```
//!
//! The directory is inside `~/.robi`, a credential directory, so the share table
//! can never export it.
//!
//! **A disk belongs to one VM.** Two sessions never mount one ext4 image: two
//! `dockerd`s on one disk corrupt it, and the same goes for `/root`. Each
//! session gets its own copy of the workspace's seed, and the seed is replaced
//! when a session stops cleanly. An image pull is therefore paid once per
//! workspace, and a volume in the seed (a Postgres volume, say) reaches later
//! sessions of the **same** workspace and never another one.

use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use microsandbox_image::ext4::{format_ext4, Ext4FormatOptions};
use robi_core::ids::SessionId;
use sha2::{Digest, Sha256};

/// Logical size of a docker disk. Sparse: the host pays for what is written.
pub const DOCKER_DISK_BYTES: u64 = 32 * 1024 * 1024 * 1024;

/// Logical size of the `/root` disk.
pub const HOME_DISK_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// Journal blocks of a fresh image (4 KiB each). Small, since the disks are
/// sparse and a 64 MiB journal on a 4 GiB disk is wasteful.
const JOURNAL_BLOCKS: u32 = 4096;

/// Longest `MSB_HOME` that keeps microsandbox's derived Unix socket inside the
/// 104-byte `sun_path` limit (spike S9: a 77-character home was refused).
pub const MAX_MSB_HOME_BYTES: usize = 64;

/// Which per-VM disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Disk {
    /// `/var/lib/docker`.
    Docker,
    /// `/root`: shell history, tool config, package caches.
    Home,
}

impl Disk {
    pub const ALL: [Disk; 2] = [Disk::Docker, Disk::Home];

    pub fn guest_path(self) -> &'static str {
        match self {
            Disk::Docker => "/var/lib/docker",
            Disk::Home => "/root",
        }
    }

    fn file(self) -> &'static str {
        match self {
            Disk::Docker => "docker.img",
            Disk::Home => "home.img",
        }
    }

    fn seed_file(self) -> &'static str {
        match self {
            Disk::Docker => "docker.seed.img",
            Disk::Home => "home.seed.img",
        }
    }

    fn bytes(self) -> u64 {
        match self {
            Disk::Docker => DOCKER_DISK_BYTES,
            Disk::Home => HOME_DISK_BYTES,
        }
    }
}

/// The directory tree, as paths. Nothing is created until a method asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    root: PathBuf,
}

impl Layout {
    /// `~/.robi/microvm` for a user whose home is `home`.
    pub fn for_home(home: &Path) -> Self {
        Self {
            root: home.join(".robi").join("microvm"),
        }
    }

    /// A layout rooted anywhere, for tests.
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime")
    }

    /// microsandbox's home. Short on purpose: see [`MAX_MSB_HOME_BYTES`].
    pub fn msb_home(&self) -> PathBuf {
        self.root.join("msb")
    }

    /// `<msb home>/sandboxes/<name>`: holds `exec.log` and the writable
    /// `guest-state`. Deleted with the session.
    pub fn sandbox_state(&self, name: &str) -> PathBuf {
        self.msb_home().join("sandboxes").join(name)
    }

    /// The directory for the workspace whose main checkout is `main`. A worktree
    /// session shares its main checkout's seeds: it is the same repository, and
    /// a fresh seed per session would pull every image again.
    pub fn workspace_dir(&self, main: &Path) -> PathBuf {
        self.root.join("workspaces").join(workspace_scope(main))
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    pub fn session_dir(&self, session: SessionId) -> PathBuf {
        self.sessions_dir().join(session.to_string())
    }

    pub fn run_pid(&self, session: SessionId) -> PathBuf {
        self.session_dir(session).join("run.pid")
    }

    pub fn disk_path(&self, session: SessionId, disk: Disk) -> PathBuf {
        self.session_dir(session).join(disk.file())
    }

    pub fn seed_path(&self, main: &Path, disk: Disk) -> PathBuf {
        self.workspace_dir(main).join(disk.seed_file())
    }
}

/// The first 12 hex characters of the SHA-256 of the main checkout.
pub fn workspace_scope(main: &Path) -> String {
    let digest = Sha256::digest(main.as_os_str().as_encoded_bytes());
    digest
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The sandbox name microsandbox knows the session's VM by.
pub fn sandbox_name(session: SessionId) -> String {
    format!("robi-{session}")
}

/// Where a prepared disk came from, for the boot log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The session already had one: a recreation keeps it.
    Kept,
    /// A clone of the workspace seed.
    Seed,
    /// A new blank ext4 image: the workspace has no seed yet.
    Blank,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Kept => "kept",
            Origin::Seed => "cloned from seed",
            Origin::Blank => "blank",
        }
    }
}

/// A disk ready to attach, and the seed it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub path: PathBuf,
    pub origin: Origin,
    /// The modification time of the seed this disk was cloned from, `None` when
    /// there was no seed. Promotion compares it, so a newer seed is not lost.
    pub cloned_from: Option<SystemTime>,
}

/// Makes the session's disk if it has none: a copy of the workspace seed, or a
/// blank ext4 image. An existing session disk is kept, which is how the docker
/// disk survives a recreation of the VM.
pub fn prepare(
    layout: &Layout,
    main: &Path,
    session: SessionId,
    disk: Disk,
) -> io::Result<Prepared> {
    let path = layout.disk_path(session, disk);
    let seed = layout.seed_path(main, disk);
    let seed_time = modified(&seed);
    if path.exists() {
        return Ok(Prepared {
            path,
            origin: Origin::Kept,
            cloned_from: seed_time,
        });
    }
    private_dir(path.parent().unwrap_or(layout.root()))?;
    if seed.exists() {
        // `std::fs::copy` clones on APFS and with reflinks where the platform's
        // `copy_file_range` supports it, and copies otherwise. The image is
        // sparse either way.
        clone_file(&seed, &path)?;
    } else {
        blank_image(&path, disk.bytes())?;
    }
    Ok(Prepared {
        path,
        origin: if seed.exists() {
            Origin::Seed
        } else {
            Origin::Blank
        },
        cloned_from: seed_time,
    })
}

/// Makes `path` a blank, sparse, formatted ext4 image. The formatter is
/// microsandbox's own, so a host with no `mkfs` can still make the disk.
pub fn blank_image(path: &Path, bytes: u64) -> io::Result<()> {
    format_ext4(
        path,
        &Ext4FormatOptions {
            size_bytes: bytes,
            journal_blocks: JOURNAL_BLOCKS,
        },
    )
    .map_err(|err| io::Error::other(format!("could not format {}: {err:?}", path.display())))
}

/// On a clean stop, the session's disk becomes the workspace's seed, unless a
/// newer seed was written since this disk was cloned: that one is another
/// session's, and replacing it would lose its images. Returns whether it did.
pub fn promote(
    layout: &Layout,
    main: &Path,
    session: SessionId,
    disk: Disk,
    cloned_from: Option<SystemTime>,
) -> io::Result<bool> {
    let from = layout.disk_path(session, disk);
    let seed = layout.seed_path(main, disk);
    if !from.exists() || modified(&seed) != cloned_from {
        return Ok(false);
    }
    private_dir(seed.parent().unwrap_or(layout.root()))?;
    // Write beside the seed and rename over it, so a crash leaves the old seed.
    let staging = seed.with_extension("img.tmp");
    clone_file(&from, &staging)?;
    std::fs::rename(&staging, &seed)?;
    Ok(true)
}

/// Removes everything the session owns: its disks, `run.pid`, and the
/// microsandbox state directory with its logs and writable `guest-state`.
pub fn remove_session(layout: &Layout, session: SessionId) -> io::Result<()> {
    remove_dir(&layout.session_dir(session))?;
    remove_dir(&layout.sandbox_state(&sandbox_name(session)))
}

fn remove_dir(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

fn clone_file(from: &Path, to: &Path) -> io::Result<()> {
    let _ = std::fs::remove_file(to);
    std::fs::copy(from, to).map(|_| ())
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
}

/// A directory only the user can read: the disks hold the session's images and
/// whatever it wrote to `/root`.
pub fn private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// What `run.pid` holds: Robi's pid and the sandbox name.
pub fn write_run_pid(layout: &Layout, session: SessionId) -> io::Result<()> {
    private_dir(&layout.session_dir(session))?;
    std::fs::write(
        layout.run_pid(session),
        format!("{} {}\n", std::process::id(), sandbox_name(session)),
    )
}

/// One `run.pid` read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunPid {
    pub session_dir: PathBuf,
    pub robi_pid: u32,
    pub sandbox: String,
}

/// Every `run.pid` under `sessions/`, for the orphan sweep.
pub fn read_run_pids(layout: &Layout) -> Vec<RunPid> {
    let Ok(entries) = std::fs::read_dir(layout.sessions_dir()) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let dir = entry.path();
            let text = std::fs::read_to_string(dir.join("run.pid")).ok()?;
            let (pid, name) = text.trim().split_once(' ')?;
            Some(RunPid {
                session_dir: dir,
                robi_pid: pid.parse().ok()?,
                sandbox: name.to_owned(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sandbox::masks::testing::scratch_dir;

    fn layout(name: &str) -> Layout {
        Layout::at(scratch_dir(name).join("microvm"))
    }

    #[test]
    fn the_layout_matches_the_design() {
        let layout = Layout::for_home(Path::new("/home/ada"));
        assert_eq!(layout.root(), Path::new("/home/ada/.robi/microvm"));
        assert_eq!(layout.msb_home(), Path::new("/home/ada/.robi/microvm/msb"));
        let session = SessionId::new();
        assert_eq!(
            layout.disk_path(session, Disk::Docker),
            layout.session_dir(session).join("docker.img")
        );
        assert!(layout
            .seed_path(Path::new("/w/app"), Disk::Home)
            .ends_with("home.seed.img"));
    }

    #[test]
    fn the_msb_home_fits_the_socket_budget_for_an_ordinary_home() {
        let layout = Layout::for_home(Path::new("/Users/someone"));
        assert!(layout.msb_home().as_os_str().len() <= MAX_MSB_HOME_BYTES);
    }

    #[test]
    fn two_workspaces_never_share_a_seed_and_a_worktree_shares_its_checkout() {
        let layout = Layout::at(PathBuf::from("/m"));
        let a = layout.seed_path(Path::new("/w/a"), Disk::Docker);
        let b = layout.seed_path(Path::new("/w/b"), Disk::Docker);
        assert_ne!(a, b);
        assert_eq!(a, layout.seed_path(Path::new("/w/a"), Disk::Docker));
    }

    #[test]
    fn a_first_disk_is_a_blank_sparse_image_of_the_logical_size() {
        let layout = layout("microvm-disk-blank");
        let main = Path::new("/w/app");
        let session = SessionId::new();
        let made = prepare(&layout, main, session, Disk::Home).unwrap();
        assert_eq!(made.cloned_from, None);
        assert_eq!(made.origin, Origin::Blank);
        let meta = std::fs::metadata(&made.path).unwrap();
        assert_eq!(meta.len(), HOME_DISK_BYTES);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // Sparse: far fewer bytes on disk than the logical size.
            assert!(meta.blocks() * 512 < HOME_DISK_BYTES / 4);
        }
    }

    #[test]
    fn an_existing_session_disk_is_kept_across_a_recreation() {
        let layout = layout("microvm-disk-keep");
        let main = Path::new("/w/app");
        let session = SessionId::new();
        let first = prepare(&layout, main, session, Disk::Docker).unwrap();
        std::fs::write(&first.path, b"layers").unwrap();
        let second = prepare(&layout, main, session, Disk::Docker).unwrap();
        assert_eq!(second.origin, Origin::Kept);
        assert_eq!(std::fs::read(second.path).unwrap(), b"layers");
    }

    #[test]
    fn a_new_session_starts_from_the_workspace_seed_and_another_workspace_does_not() {
        let layout = layout("microvm-disk-seed");
        let main = Path::new("/w/app");
        let seed = layout.seed_path(main, Disk::Docker);
        private_dir(seed.parent().unwrap()).unwrap();
        std::fs::write(&seed, b"pulled postgres").unwrap();

        let same = prepare(&layout, main, SessionId::new(), Disk::Docker).unwrap();
        assert_eq!(std::fs::read(&same.path).unwrap(), b"pulled postgres");
        assert!(same.cloned_from.is_some());
        assert_eq!(same.origin, Origin::Seed);

        let other = prepare(
            &layout,
            Path::new("/w/other"),
            SessionId::new(),
            Disk::Docker,
        )
        .unwrap();
        assert_ne!(std::fs::read(&other.path).unwrap(), b"pulled postgres");
    }

    #[test]
    fn a_clean_stop_promotes_the_disk_to_the_seed() {
        let layout = layout("microvm-disk-promote");
        let main = Path::new("/w/app");
        let session = SessionId::new();
        let made = prepare(&layout, main, session, Disk::Docker).unwrap();
        std::fs::write(&made.path, b"images").unwrap();
        assert!(promote(&layout, main, session, Disk::Docker, made.cloned_from).unwrap());
        assert_eq!(
            std::fs::read(layout.seed_path(main, Disk::Docker)).unwrap(),
            b"images"
        );
    }

    #[test]
    fn a_newer_seed_is_not_replaced_by_an_older_clone() {
        let layout = layout("microvm-disk-newer");
        let main = Path::new("/w/app");
        let early = SessionId::new();
        let made = prepare(&layout, main, early, Disk::Docker).unwrap();
        std::fs::write(&made.path, b"early").unwrap();
        // Another session stops first and writes the seed.
        let late = SessionId::new();
        let other = prepare(&layout, main, late, Disk::Docker).unwrap();
        std::fs::write(&other.path, b"late").unwrap();
        assert!(promote(&layout, main, late, Disk::Docker, other.cloned_from).unwrap());
        // The early session's clone predates that seed.
        assert!(!promote(&layout, main, early, Disk::Docker, made.cloned_from).unwrap());
        assert_eq!(
            std::fs::read(layout.seed_path(main, Disk::Docker)).unwrap(),
            b"late"
        );
    }

    #[test]
    fn deleting_a_session_removes_its_disks_pid_and_microsandbox_state() {
        let layout = layout("microvm-disk-remove");
        let main = Path::new("/w/app");
        let session = SessionId::new();
        prepare(&layout, main, session, Disk::Home).unwrap();
        write_run_pid(&layout, session).unwrap();
        let state = layout.sandbox_state(&sandbox_name(session));
        std::fs::create_dir_all(state.join("logs")).unwrap();
        std::fs::write(state.join("logs/exec.log"), "output").unwrap();
        let seed = layout.seed_path(main, Disk::Home);
        private_dir(seed.parent().unwrap()).unwrap();
        std::fs::write(&seed, b"seed").unwrap();

        remove_session(&layout, session).unwrap();
        assert!(!layout.session_dir(session).exists());
        assert!(!state.exists());
        // The workspace's seed outlives the session.
        assert!(seed.exists());
        // And removing twice is fine.
        remove_session(&layout, session).unwrap();
    }

    #[test]
    fn run_pid_round_trips_for_the_orphan_sweep() {
        let layout = layout("microvm-disk-pid");
        let session = SessionId::new();
        write_run_pid(&layout, session).unwrap();
        let found = read_run_pids(&layout);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].robi_pid, std::process::id());
        assert_eq!(found[0].sandbox, sandbox_name(session));
    }

    #[cfg(unix)]
    #[test]
    fn the_session_directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let layout = layout("microvm-disk-mode");
        let session = SessionId::new();
        write_run_pid(&layout, session).unwrap();
        let mode = std::fs::metadata(layout.session_dir(session))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o077, 0);
    }
}
