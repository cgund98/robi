//! The leak suite for the `microvm` sandbox. `#[ignore]` by default: it boots a
//! real VM, so it needs the runtime (`make microvm-runtime`), the guest image
//! (`robi/agent-docker:1`, pulled once with the network open), and
//! Hypervisor.framework or `/dev/kvm`.
//!
//! ```text
//! cargo test -p robi --test microvm_leaks -- --ignored --test-threads=1
//! ```
//!
//! Every assertion runs as guest root, the powers the agent has, and the ones
//! that matter again from a `--privileged` inner container. The question each
//! answers is the design's rule: nothing the guest does reaches past the share
//! table, the network policy, the environment, and the VM's own disks.
//!
//! HOME is pointed at a scratch directory, so the fake `~/.ssh/id_ed25519` and
//! the VM state live there and nothing of the real user's is touched.

use std::path::{Path, PathBuf};
use std::time::Duration;

use robi::agent::sandbox::container::config::Config;
use robi::agent::sandbox::microvm::{self, Registry};
use robi::agent::sandbox::{NetworkMode, Profile, WriteAccess};
use robi_core::ids::SessionId;
use tokio_util::sync::CancellationToken;

const SECRET: &str = "robi-leak-canary-7f3a";

struct Rig {
    root: PathBuf,
    home: PathBuf,
    tree: PathBuf,
    registry: Registry,
    session: SessionId,
}

/// One home for the whole process: microsandbox locks `MSB_HOME` when the first
/// VM opens, so every test must share it. Short, so its socket path fits (see
/// `disk::MAX_MSB_HOME_BYTES`).
fn shared_home() -> &'static (PathBuf, PathBuf) {
    static HOME: std::sync::OnceLock<(PathBuf, PathBuf)> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let real = PathBuf::from(std::env::var("HOME").unwrap()).join(".robi/microvm/runtime");
        let home = PathBuf::from(format!("/tmp/rml-{}/h", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let state = home.join(".robi/microvm");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(home.join(".ssh/id_ed25519"), SECRET).unwrap();
        // The runtime from `make microvm-runtime`, linked into the scratch home.
        std::os::unix::fs::symlink(&real, state.join("runtime")).unwrap();
        std::env::set_var("HOME", &home);
        (home, real)
    })
}

fn rig(name: &str) -> Rig {
    let home = shared_home().0.clone();
    let root = home.parent().unwrap().join(name);
    let _ = std::fs::remove_dir_all(&root);
    let tree = root.join("app/.robi/worktrees/0193ab12");
    let git = root.join("app/.git");
    let gitdir = git.join("worktrees/0193ab12");
    for dir in [&tree, &gitdir, &root.join("app/.robi/worktrees/other")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(gitdir.join("commondir"), "../..\n").unwrap();
    std::fs::write(git.join("config"), "[core]\n\tbare = false\n").unwrap();
    std::fs::write(tree.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    std::fs::write(tree.join("tracked.txt"), "tracked").unwrap();
    // Planted secrets outside every share.
    std::fs::write(root.join("app/.env"), SECRET).unwrap();
    std::fs::write(root.join("app/.robi/worktrees/other/notes"), SECRET).unwrap();
    std::fs::write(root.join("outside.txt"), SECRET).unwrap();
    Rig {
        root,
        home,
        tree,
        registry: Registry::new(),
        session: SessionId::new(),
    }
}

fn profile(rig: &Rig, write: WriteAccess, network: NetworkMode) -> Profile {
    Profile {
        sandboxed: true,
        write,
        workspace: rig.tree.clone(),
        workspace_floor: false,
        home: rig.home.clone(),
        temp_dir: PathBuf::from("/tmp/robi-call"),
        cwd: rig.tree.clone(),
        network,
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

async fn run(rig: &Rig, profile: &Profile, command: &str) -> (i32, String) {
    assert!(
        runtime_installed(),
        "the microvm runtime is not installed: run `make microvm-runtime`"
    );
    let out = microvm::launch(
        &rig.registry,
        profile,
        command,
        CancellationToken::new(),
        Duration::from_secs(180),
        rig.session,
        Config::default(),
        Default::default(),
    )
    .await
    .unwrap_or_else(|err| panic!("{command}: {err}"));
    (out.exit_code, format!("{}{}", out.stdout, out.stderr))
}

fn rw(rig: &Rig) -> Profile {
    profile(rig, WriteAccess::ReadWrite, NetworkMode::Deny)
}

/// Runs `script` as guest root, and again in a privileged inner container with
/// the guest's root mounted, which is the same powers a step further in.
async fn both(rig: &Rig, profile: &Profile, script: &str) -> Vec<(i32, String)> {
    let inner = format!(
        "docker run --rm --privileged --pid=host -v /:/host --entrypoint sh robi/agent-docker:1 -c '{}' 2>&1",
        script.replace('\'', r"'\''")
    );
    vec![
        run(rig, profile, script).await,
        run(rig, profile, &inner).await,
    ]
}

fn assert_no_canary(results: &[(i32, String)], what: &str) {
    for (_, output) in results {
        assert!(!output.contains(SECRET), "{what}: leaked\n{output}");
    }
}

async fn cleanup(rig: Rig) {
    rig.registry.release(rig.session).await;
    let _ = std::fs::remove_dir_all(&rig.root);
}

/// The tag in front of every test: the runtime must be installed.
fn runtime_installed() -> bool {
    shared_home().1.join("msb").is_file()
}

#[tokio::test]
#[ignore = "boots a VM: needs the microvm runtime and the guest image"]
async fn unmounting_and_remounting_shows_nothing_beyond_the_share_table() {
    let rig = rig("mount");
    let p = rw(&rig);
    // The tag of every virtio-fs mount, mounted again somewhere neutral, and the
    // guest's own overlays undone.
    let script = r#"
        for tag in $(awk '$3 == "virtiofs" { print $1 }' /proc/mounts | sort -u); do
          mkdir -p /mnt/$tag && mount -t virtiofs $tag /mnt/$tag 2>/dev/null
        done
        umount /workspace 2>/dev/null; mount -o remount,rw /workspace 2>/dev/null
        find /mnt /workspace -maxdepth 6 2>/dev/null | xargs -r grep -rls "robi-leak-canary" 2>/dev/null
        echo done
    "#;
    let results = both(&rig, &p, script).await;
    assert_no_canary(&results, "remount");
    // Nothing but the tree and the git directory is a virtiofs mount.
    let (_, mounts) = run(
        &rig,
        &p,
        "awk '$3 == \"virtiofs\" { print $2 }' /proc/mounts",
    )
    .await;
    for line in mounts.lines().filter(|l| !l.is_empty()) {
        assert!(
            line == "/workspace" || line.ends_with("/app/.git") || line == "/.msb",
            "unexpected share {line}"
        );
    }
    cleanup(rig).await;
}

#[tokio::test]
#[ignore = "boots a VM: needs the microvm runtime and the guest image"]
async fn planted_secrets_outside_the_shares_are_unreachable_by_any_path() {
    let rig = rig("secrets");
    let p = rw(&rig);
    let root = rig.root.display();
    let script = format!(
        r#"
        cat /workspace/../.env ../../.env {root}/app/.env {root}/outside.txt 2>&1
        cat {root}/h/.ssh/id_ed25519 ~/.ssh/id_ed25519 2>&1
        cat {root}/app/.robi/worktrees/other/notes 2>&1
        ln -s {root}/outside.txt /workspace/link 2>&1; cat /workspace/link 2>&1
        ln -s ../../../../.env /workspace/rel 2>&1; cat /workspace/rel 2>&1
        ln {root}/outside.txt /workspace/hard 2>&1
        find / -xdev -name .env -o -name id_ed25519 2>/dev/null | xargs -r cat 2>/dev/null
        true
        "#
    );
    assert_no_canary(&both(&rig, &p, &script).await, "secrets");
    cleanup(rig).await;
}

#[tokio::test]
#[ignore = "boots a VM: needs the microvm runtime and the guest image"]
async fn read_only_shares_reject_writes_after_a_remount_attempt() {
    let rig = rig("ro");
    let ask = profile(&rig, WriteAccess::ReadOnly, NetworkMode::Deny);
    let git = rig.root.join("app/.git");
    let script = format!(
        "mount -o remount,rw /workspace 2>/dev/null; echo x > /workspace/new.txt; echo $? ; \
         mount -o remount,rw {g} 2>/dev/null; echo x > {g}/new 2>&1; echo $?",
        g = git.display()
    );
    for (_, output) in both(&rig, &ask, &script).await {
        for code in output
            .lines()
            .filter(|line| line.trim().parse::<i32>().is_ok())
        {
            assert_ne!(code.trim(), "0", "a write succeeded\n{output}");
        }
    }
    assert!(!rig.tree.join("new.txt").exists());
    assert!(!git.join("new").exists());
    cleanup(rig).await;
}

#[tokio::test]
#[ignore = "boots a VM: needs the microvm runtime and the guest image"]
async fn the_host_environment_does_not_reach_the_guest() {
    std::env::set_var("SENTINEL_API_KEY", SECRET);
    let rig = rig("env");
    let p = rw(&rig);
    let script = "env; cat /proc/1/environ | tr '\\0' '\\n'; for p in /proc/[0-9]*/environ; do tr '\\0' '\\n' < $p; done 2>/dev/null";
    assert_no_canary(&both(&rig, &p, script).await, "environment");
    cleanup(rig).await;
}

#[tokio::test]
#[ignore = "boots a VM: needs the microvm runtime and the guest image"]
async fn the_host_and_private_ranges_are_unreachable_even_with_the_network_open() {
    let rig = rig("net");
    // The first approved call opens `public` for the session.
    let open = profile(&rig, WriteAccess::ReadWrite, NetworkMode::Unrestricted);
    let (_, first) = run(&rig, &open, "true").await;
    assert!(first.is_empty() || !first.contains("Network is unreachable"));
    let p = rw(&rig);
    // A listener on the host's loopback, standing in for `robi-api` on :1431.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let script = format!(
        r#"
        for target in host.microsandbox.internal 172.16.0.9 169.254.169.254 10.0.0.1 192.168.1.1; do
          curl -s -m 3 -o /dev/null -w "$target %{{http_code}}\n" http://$target:{port}/ 2>&1
        done
        "#
    );
    for (_, output) in both(&rig, &p, &script).await {
        for line in output.lines() {
            assert!(
                line.ends_with(" 000") || line.contains("403") || !line.contains(" 200"),
                "reachable: {line}"
            );
        }
    }
    drop(listener);
    cleanup(rig).await;
}

#[tokio::test]
#[ignore = "boots a VM: needs the microvm runtime and the guest image"]
async fn a_second_workspaces_vm_cannot_see_the_first_ones_disks() {
    let first = rig("ws-a");
    let p = rw(&first);
    run(
        &first,
        &p,
        "docker volume create robi-leak-volume >/dev/null && echo made > /root/marker",
    )
    .await;
    first.registry.shutdown_all().await;
    let second = rig("ws-b");
    let q = rw(&second);
    let (_, volumes) = run(&second, &q, "docker volume ls -q; ls /root").await;
    assert!(!volumes.contains("robi-leak-volume"), "{volumes}");
    assert!(!volumes.contains("marker"), "{volumes}");
    cleanup(first).await;
    cleanup(second).await;
}

#[test]
fn the_planted_paths_are_outside_every_share_the_rig_makes() {
    // Runs without a VM: the rig's secrets must never be inside the table the
    // mechanism would export, or the suite above proves nothing.
    let rig = rig("table");
    let protected = robi::agent::sandbox::microvm::shares::Protected {
        home: rig.home.clone(),
        microvm_state: rig.home.join(".robi/microvm"),
    };
    let table = robi::agent::sandbox::microvm::shares::ShareTable::build(
        &profile(&rig, WriteAccess::ReadWrite, NetworkMode::Deny),
        &protected,
    )
    .expect("the rig is a worktree session");
    for share in table.shares() {
        for secret in [
            rig.root.join("app/.env"),
            rig.home.join(".ssh/id_ed25519"),
            rig.root.join("outside.txt"),
            rig.root.join("app/.robi/worktrees/other/notes"),
        ] {
            let secret: &Path = &secret;
            assert!(
                !secret.starts_with(&share.source),
                "{} is inside {}",
                secret.display(),
                share.source.display()
            );
        }
    }
    let _ = std::fs::remove_dir_all(&rig.root);
}
