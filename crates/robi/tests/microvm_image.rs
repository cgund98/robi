//! Booting the `microvm` sandbox from a local image archive. `#[ignore]` by
//! default: it boots real VMs, so it needs the runtime (`make microvm-runtime`),
//! Hypervisor.framework or `/dev/kvm`, and two `docker save` archives of images
//! built `FROM robi/agent-docker:1` that each write a different
//! `/etc/robi-image-marker`:
//!
//! ```text
//! ROBI_MICROVM_ARCHIVE_V1=/path/v1.tar ROBI_MICROVM_ARCHIVE_V2=/path/v2.tar \
//! ROBI_MICROVM_ARCHIVE_TAG=acme/agent:v1 \
//!   cargo test -p robi --test microvm_image -- --ignored --test-threads=1
//! ```
//!
//! `ROBI_MICROVM_ARCHIVE_TAG` is the `RepoTags` entry inside the first archive.
//! The test checks it never stays in microsandbox's cache, which is what stops an
//! archive from replacing an image another workspace boots.
//!
//! HOME is a scratch directory, so the VM state and image cache live there.

use std::path::{Path, PathBuf};
use std::time::Duration;

use robi::agent::sandbox::container::config::{Config, MicroVmImage};
use robi::agent::sandbox::microvm::{self, Registry};
use robi::agent::sandbox::{CommandOutput, NetworkMode, Profile, WriteAccess};
use robi_core::ids::SessionId;
use tokio_util::sync::CancellationToken;

struct Rig {
    root: PathBuf,
    home: PathBuf,
    tree: PathBuf,
    registry: Registry,
    session: SessionId,
}

/// The same shape as `microvm_leaks.rs`: a worktree session of a scratch repo,
/// and a scratch HOME with the real runtime linked in.
fn rig() -> Rig {
    // `RUST_LOG=robi=info` shows the provisioning log lines with timings.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init();
    let real = PathBuf::from(std::env::var("HOME").unwrap()).join(".robi/microvm/runtime");
    let home = PathBuf::from(format!("/tmp/rmi-{}/h", std::process::id()));
    let _ = std::fs::remove_dir_all(home.parent().unwrap());
    let state = home.join(".robi/microvm");
    std::fs::create_dir_all(&state).unwrap();
    std::os::unix::fs::symlink(&real, state.join("runtime")).unwrap();
    std::env::set_var("HOME", &home);

    let root = home.parent().unwrap().join("ws");
    let tree = root.join("app/.robi/worktrees/0193ab12");
    let git = root.join("app/.git");
    let gitdir = git.join("worktrees/0193ab12");
    for dir in [&tree, &gitdir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
    std::fs::write(git.join("config"), "[core]\n\tbare = false\n").unwrap();
    std::fs::write(tree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    Rig {
        root,
        home,
        tree,
        registry: Registry::new(),
        session: SessionId::new(),
    }
}

fn profile(rig: &Rig) -> Profile {
    Profile {
        sandboxed: true,
        write: WriteAccess::ReadWrite,
        workspace: rig.tree.clone(),
        workspace_floor: false,
        home: rig.home.clone(),
        temp_dir: PathBuf::from("/tmp/robi-call"),
        cwd: rig.tree.clone(),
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

async fn run(rig: &Rig, archive: &Path, command: &str) -> CommandOutput {
    let config = Config {
        microvm_image: MicroVmImage::Archive(archive.to_path_buf()),
        ..Config::default()
    };
    microvm::launch(
        &rig.registry,
        &profile(rig),
        command,
        CancellationToken::new(),
        Duration::from_secs(300),
        rig.session,
        config,
        Default::default(),
    )
    .await
    .unwrap_or_else(|err| panic!("{command}: {err}"))
}

fn archive(var: &str) -> PathBuf {
    let path = PathBuf::from(std::env::var(var).unwrap_or_else(|_| panic!("set {var}")));
    assert!(path.is_file(), "{var}: {} is not a file", path.display());
    path
}

async fn cached_references() -> Vec<String> {
    microsandbox::Image::list()
        .await
        .unwrap()
        .iter()
        .map(|image| image.reference().to_owned())
        .collect()
}

#[tokio::test]
#[ignore = "boots a VM: needs the microvm runtime and two image archives"]
async fn an_archive_boots_reboots_on_change_and_never_keeps_its_own_tag() {
    let v1 = archive("ROBI_MICROVM_ARCHIVE_V1");
    let v2 = archive("ROBI_MICROVM_ARCHIVE_V2");
    let own_tag = std::env::var("ROBI_MICROVM_ARCHIVE_TAG").expect("set ROBI_MICROVM_ARCHIVE_TAG");
    let rig = rig();
    let probe = "cat /etc/robi-image-marker && docker info --format '{{.ServerVersion}}'";

    // First boot imports v1 and says so.
    let first = run(&rig, &v1, probe).await;
    assert_eq!(first.exit_code, 0, "{}{}", first.stdout, first.stderr);
    assert!(first.stdout.starts_with("v1"), "{}", first.stdout);
    let notice = first.notice.clone().unwrap_or_default();
    assert!(notice.starts_with("Imported "), "{notice:?}");

    let refs = cached_references().await;
    eprintln!("cache after v1: {refs:?}");
    assert!(
        refs.iter()
            .any(|reference| reference.contains("robi-local/w")),
        "{refs:?}"
    );
    assert!(
        !refs
            .iter()
            .any(|reference| reference.ends_with(own_tag.as_str())),
        "the archive's own tag {own_tag} stayed in the cache: {refs:?}"
    );

    // The image's own PATH applies, so a tool the base installed outside the
    // system directories (nvm's node here) resolves. A fixed PATH from Robi
    // used to hide it.
    let tools = run(
        &rig,
        &v1,
        "echo \"$PATH\" && command -v node && node --version",
    )
    .await;
    assert_eq!(tools.exit_code, 0, "{}{}", tools.stdout, tools.stderr);
    assert!(
        tools.stdout.contains("/usr/local/nvm/current/bin"),
        "the image's PATH was replaced: {}",
        tools.stdout
    );

    // Same archive again: no import, same VM.
    let again = run(&rig, &v1, "cat /etc/robi-image-marker").await;
    assert!(again.stdout.starts_with("v1"), "{}", again.stdout);
    assert_eq!(again.notice, None);

    // A different archive at the same path is a new tag: reboot onto v2.
    let path = rig.root.join("agent.tar");
    std::fs::copy(&v1, &path).unwrap();
    let on_copy = run(&rig, &path, "cat /etc/robi-image-marker").await;
    assert!(on_copy.stdout.starts_with("v1"), "{}", on_copy.stdout);
    std::fs::copy(&v2, &path).unwrap();
    let rebuilt = run(&rig, &path, probe).await;
    assert_eq!(rebuilt.exit_code, 0, "{}{}", rebuilt.stdout, rebuilt.stderr);
    assert!(rebuilt.stdout.starts_with("v2"), "{}", rebuilt.stdout);
    assert!(rebuilt.notice.unwrap_or_default().starts_with("Imported "));

    // Only the newest import of this workspace is left.
    let refs = cached_references().await;
    eprintln!("cache after v2: {refs:?}");
    let ours: Vec<_> = refs
        .iter()
        .filter(|reference| reference.contains("robi-local/w"))
        .collect();
    assert_eq!(ours.len(), 1, "{refs:?}");

    rig.registry.release(rig.session).await;
    let _ = std::fs::remove_dir_all(rig.home.parent().unwrap());
}
