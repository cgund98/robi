//! `shell` inside a libkrun microVM, with Docker in the guest.
//!
//! One VM serves one session. It is created on the first sandboxed command,
//! reused by every later one, and stopped on session delete, after ten idle
//! minutes, or on a clean exit. The guest runs its own `dockerd`, so the agent
//! uses `docker` and `docker compose` directly. Robi starts, stops, and isolates
//! the VM; it does not manage services.
//!
//! **The host draws every boundary.** Docker needs root, so the agent is root in
//! the guest, and anything the guest sets up it can undo. The only boundaries
//! that hold are the ones the host enforces: the share table, the network
//! policy, the process environment, and the VM's own disks. A boundary that can
//! only be drawn in the guest is not drawn: the command is refused. See
//! `docs/src/design/tools/microvm-sandbox.md`.
//!
//! The submodules that need no VM are [`shares`], [`policy`], [`disk`], and
//! [`runtime`]. This file, `spec.rs`, and the import half of `image.rs` are the
//! only ones that name microsandbox.

pub mod disk;
pub mod image;
pub mod policy;
pub mod reaper;
pub mod runtime;
pub mod shares;
mod spec;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use microsandbox::ExecEvent;
use robi_core::ids::SessionId;
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::agent::sandbox::container::config::{Config, ConfigError, MicroVmImage};
use crate::agent::sandbox::profile::NetworkMode;
use crate::agent::sandbox::{CommandOutput, OutputStream, Profile, Tap, OUTPUT_LIMIT};

use self::disk::{Disk, Layout};
use self::image::BootImage;
use self::policy::{Egress, Policy};
use self::runtime::{PreflightError, Probe, Runtime};
use self::shares::{Protected, Refusal, ShareTable};

/// How long `dockerd` gets to answer `docker info` after a boot.
const DOCKERD_READY_SECONDS: u32 = 60;

/// How long a clean stop waits for `dockerd` and the VM before killing it.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Error)]
pub enum SandboxError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error(transparent)]
    Preflight(#[from] PreflightError),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("the microvm could not be started: {0}")]
    Boot(String),
    #[error("microvm setup failed: {0}")]
    Setup(String),
}

/// Everything fixed when a VM boots. A call whose inputs hash differently stops
/// the VM and boots another before the command runs. The disks survive.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    shares: String,
    egress: Egress,
    /// The resolved image: for an archive, its content tag, so a rebuilt
    /// archive reboots the VM even though `config` names the same path.
    image: BootImage,
    config: Config,
}

struct Booted {
    vm: microsandbox::Sandbox,
    identity: Identity,
    main: PathBuf,
    /// The seed each disk was cloned from, for promotion on a clean stop.
    cloned: HashMap<Disk, Option<std::time::SystemTime>>,
    /// Said once, on the first command after the boot that imported an archive.
    imported: Option<String>,
}

struct State {
    booted: Option<Booted>,
    /// An approved `network: "unrestricted"` call opens `public` for the rest of
    /// the session. It is kept here, outside the VM, so a reaped or recreated VM
    /// comes back open and a new session starts closed.
    egress_granted: bool,
    last_used: Instant,
}

/// The VM serving one session.
pub struct Sandbox {
    session: SessionId,
    layout: Layout,
    state: Mutex<State>,
}

impl Sandbox {
    fn new(session: SessionId, layout: Layout) -> Self {
        Self {
            session,
            layout,
            state: Mutex::new(State {
                booted: None,
                egress_granted: false,
                last_used: Instant::now(),
            }),
        }
    }

    /// Runs one command, booting or recreating the VM first when needed.
    #[allow(clippy::too_many_arguments)]
    pub async fn exec(
        &self,
        profile: &Profile,
        command: &str,
        timeout: Duration,
        cancel: CancellationToken,
        config: Config,
        network: NetworkMode,
        tap: Tap,
    ) -> Result<CommandOutput, SandboxError> {
        policy::check_config(&config)?;
        let (table, main, cwd, boot_image) =
            plan(profile, &self.layout, &config.microvm_image).await?;

        let mut state = self.state.lock().await;
        let was_open = config.network_open || state.egress_granted;
        if network == NetworkMode::Unrestricted {
            state.egress_granted = true;
        }
        let policy = policy::resolve(&config, network, state.egress_granted);
        let identity = Identity {
            shares: table.hash().to_owned(),
            egress: policy.egress,
            image: boot_image,
            config: config.clone(),
        };

        let current = state
            .booted
            .as_ref()
            .is_some_and(|booted| booted.identity == identity);
        if !current {
            match state.booted.take() {
                Some(old) => {
                    tracing::info!(
                        session = %self.session,
                        changed = %identity_changes(&old.identity, &identity).join(","),
                        "microvm inputs changed; replacing the vm"
                    );
                    self.stop(old, true).await;
                }
                None => tracing::info!(session = %self.session, "no microvm running; booting one"),
            }
            state.booted = Some(self.boot(&table, policy, &config, identity, main).await?);
        }
        let booted = state
            .booted
            .as_mut()
            .ok_or_else(|| SandboxError::Boot("no VM".into()))?;
        let imported = booted.imported.take();
        let mut output = run(booted, self.session, command, &cwd, timeout, cancel, tap).await?;
        state.last_used = Instant::now();
        let mut notices: Vec<String> = imported.into_iter().collect();
        // The first approved call opened the network for the session: say so, so
        // the model does not ask again.
        if network == NetworkMode::Unrestricted && !was_open {
            notices.push(policy::GRANT_NOTICE.to_owned());
        }
        if !notices.is_empty() {
            output.notice = Some(notices.join(" "));
        }
        Ok(output)
    }

    async fn boot(
        &self,
        table: &ShareTable,
        policy: Policy,
        config: &Config,
        identity: Identity,
        main: PathBuf,
    ) -> Result<Booted, SandboxError> {
        let session = self.session;
        let started = Instant::now();
        tracing::info!(
            %session,
            image = identity.image.reference(),
            pull = identity.image.may_pull(),
            egress = ?identity.egress,
            shares = table.shares().len(),
            memory_mb = config.memory_mb,
            cpus = config.cpus,
            "microvm boot starting"
        );
        let result = self
            .boot_phases(table, policy, config, identity, main)
            .await;
        let elapsed_ms = ms(started);
        match &result {
            Ok(_) => tracing::info!(%session, elapsed_ms, "microvm boot finished"),
            Err(err) => tracing::warn!(%session, elapsed_ms, %err, "microvm boot failed"),
        }
        result
    }

    /// [`Self::boot`] without the summary lines: each phase logs its own time.
    ///
    /// Erased to a `dyn` future, as `launch` is: the SDK's futures are deep, and
    /// without the erasure proving `launch`'s future `Send` overflows the trait
    /// solver once `boot` wraps this one.
    fn boot_phases<'a>(
        &'a self,
        table: &'a ShareTable,
        policy: Policy,
        config: &'a Config,
        identity: Identity,
        main: PathBuf,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Booted, SandboxError>> + Send + 'a>,
    > {
        Box::pin(self.boot_phases_inner(table, policy, config, identity, main))
    }

    async fn boot_phases_inner(
        &self,
        table: &ShareTable,
        policy: Policy,
        config: &Config,
        identity: Identity,
        main: PathBuf,
    ) -> Result<Booted, SandboxError> {
        let session = self.session;
        let phase = Instant::now();
        let runtime = ensure_runtime(&self.layout).await?;
        init_sdk(&self.layout, &runtime);
        tracing::info!(%session, elapsed_ms = ms(phase), "microvm runtime ready");

        // Before the disks: a bad archive should not leave a session disk behind.
        let phase = Instant::now();
        let imported = image::ensure_loaded(&identity.image, &main)
            .await
            .map_err(SandboxError::Boot)?;
        if matches!(identity.image, BootImage::Archive { .. }) {
            tracing::info!(
                %session,
                elapsed_ms = ms(phase),
                imported = imported.is_some(),
                tag = identity.image.reference(),
                "microvm image archive ready"
            );
        }

        let phase = Instant::now();
        let layout = self.layout.clone();
        let session = self.session;
        let main_dir = main.clone();
        let prepared = crate::agent::blocking::call(move || {
            let mut out = Vec::new();
            for kind in Disk::ALL {
                out.push((kind, disk::prepare(&layout, &main_dir, session, kind)?));
            }
            disk::write_run_pid(&layout, session)?;
            Ok::<_, std::io::Error>(out)
        })
        .await
        .map_err(|err| SandboxError::Setup(err.to_string()))?
        .map_err(|err| SandboxError::Setup(err.to_string()))?;
        let origin_of = |kind: Disk| {
            prepared
                .iter()
                .find(|(candidate, _)| *candidate == kind)
                .map_or("missing", |(_, made)| made.origin.as_str())
        };
        tracing::info!(
            %session,
            elapsed_ms = ms(phase),
            docker = origin_of(Disk::Docker),
            home = origin_of(Disk::Home),
            "microvm disks ready"
        );

        let path_of = |kind: Disk| {
            prepared
                .iter()
                .find(|(candidate, _)| *candidate == kind)
                .map(|(_, made)| made.path.clone())
                .unwrap_or_default()
        };
        let name = disk::sandbox_name(self.session);
        let builder = spec::builder(&spec::Spec {
            name: &name,
            image: identity.image.reference(),
            may_pull: identity.image.may_pull(),
            shares: table,
            policy,
            config,
            docker_disk: &path_of(Disk::Docker),
            home_disk: &path_of(Disk::Home),
        })
        .map_err(SandboxError::Boot)?;
        // `create` pulls a reference that is not cached, so a first boot of a
        // registry image spends most of its time here.
        let phase = Instant::now();
        let vm = builder
            .create()
            .await
            .map_err(|err| SandboxError::Boot(err.to_string()))?;
        tracing::info!(%session, elapsed_ms = ms(phase), "microvm created");

        let identity_image = identity.image.reference().to_owned();
        let phase = Instant::now();
        let ready = vm.shell(dockerd_script()).await;
        let elapsed_ms = ms(phase);
        let budget_ms = u64::from(DOCKERD_READY_SECONDS) * 1000;
        match &ready {
            Ok(out) if out.status().success && elapsed_ms * 2 > budget_ms => tracing::warn!(
                %session,
                elapsed_ms,
                budget_ms,
                "dockerd became ready, but used over half of its startup budget"
            ),
            Ok(out) if out.status().success => {
                tracing::info!(%session, elapsed_ms, budget_ms, "dockerd ready")
            }
            _ => tracing::warn!(%session, elapsed_ms, budget_ms, "dockerd did not become ready"),
        }
        match ready {
            Ok(out) if out.status().success => {}
            Ok(out) => {
                let detail = out.stderr().unwrap_or_default();
                let _ = vm.stop().await;
                return Err(SandboxError::Boot(format!(
                    "dockerd did not start in the image `{}`: {}. A microVM image must provide \
                     dockerd, docker, and dockerd-entrypoint.sh on PATH; build it FROM \
                     {}",
                    identity_image,
                    detail.trim(),
                    crate::domain::settings::keys::DEFAULT_SANDBOX_MICROVM_IMAGE,
                )));
            }
            Err(err) => {
                let _ = vm.stop().await;
                return Err(SandboxError::Boot(err.to_string()));
            }
        }
        Ok(Booted {
            vm,
            identity,
            main,
            cloned: prepared
                .into_iter()
                .map(|(kind, made)| (kind, made.cloned_from))
                .collect(),
            imported,
        })
    }

    /// Stops the VM. `promote` makes its disks the workspace's seeds; a VM that
    /// is being replaced or reaped stopped cleanly, a failed one did not.
    async fn stop(&self, booted: Booted, promote: bool) {
        let Booted {
            vm, main, cloned, ..
        } = booted;
        let session = self.session;
        let started = Instant::now();
        let budget_ms = ms_of(STOP_TIMEOUT);
        tracing::info!(%session, promote, "microvm stop starting");
        // Let `dockerd` finish writing, so the image is consistent when copied.
        let phase = Instant::now();
        let quiesce = tokio::time::timeout(STOP_TIMEOUT, vm.shell(QUIESCE_SCRIPT)).await;
        let clean = matches!(&quiesce, Ok(Ok(out)) if out.status().success);
        let elapsed_ms = ms(phase);
        match &quiesce {
            Err(_) => {
                tracing::warn!(%session, elapsed_ms, budget_ms, "dockerd quiesce timed out; the disks will not be promoted")
            }
            Ok(_) if !clean => {
                tracing::warn!(%session, elapsed_ms, "dockerd quiesce failed; the disks will not be promoted")
            }
            Ok(_) => tracing::info!(%session, elapsed_ms, "dockerd quiesced"),
        }
        let phase = Instant::now();
        let stopped = tokio::time::timeout(STOP_TIMEOUT, vm.stop_and_wait()).await;
        if !matches!(stopped, Ok(Ok(_))) {
            let timed_out = stopped.is_err();
            let _ = tokio::time::timeout(STOP_TIMEOUT, vm.kill()).await;
            tracing::warn!(
                %session,
                elapsed_ms = ms(phase),
                budget_ms,
                timed_out,
                total_ms = ms(started),
                "the microvm did not stop cleanly and had to be killed"
            );
            return;
        }
        tracing::info!(%session, elapsed_ms = ms(phase), "microvm stopped");
        if promote && clean {
            let layout = self.layout.clone();
            let phase = Instant::now();
            let _ = crate::agent::blocking::call(move || {
                for (kind, from) in cloned {
                    if let Err(err) = disk::promote(&layout, &main, session, kind, from) {
                        tracing::warn!(%session, ?kind, %err, "could not promote a disk to the seed");
                    }
                }
            })
            .await;
            tracing::info!(%session, elapsed_ms = ms(phase), "microvm disks promoted to the workspace seeds");
        }
        tracing::info!(%session, total_ms = ms(started), clean, "microvm stop finished");
    }

    /// Stops the VM, keeping the session's disks.
    pub async fn shutdown(&self) {
        let mut state = self.state.lock().await;
        if let Some(booted) = state.booted.take() {
            self.stop(booted, true).await;
        }
    }

    /// Stops the VM when nothing has run in it for `timeout`. The entry stays,
    /// with the recorded network grant, so the next command boots another.
    pub async fn reap_if_idle(&self, timeout: Duration) -> Option<Duration> {
        let mut state = self.state.lock().await;
        let idle = Instant::now().saturating_duration_since(state.last_used);
        if state.booted.is_none() || !reaper::is_reapable(state.last_used, Instant::now(), timeout)
        {
            return None;
        }
        if let Some(booted) = state.booted.take() {
            self.stop(booted, true).await;
        }
        Some(idle)
    }

    /// Stops the VM and removes everything the session owns: its disks,
    /// `run.pid`, and microsandbox's logs and config for it.
    async fn destroy(&self) {
        self.shutdown().await;
        let name = disk::sandbox_name(self.session);
        let _ = microsandbox::Sandbox::remove(&name).await;
        let layout = self.layout.clone();
        let session = self.session;
        let _ = crate::agent::blocking::call(move || disk::remove_session(&layout, session)).await;
    }
}

/// The share table, the main checkout, the guest's working directory, and the
/// image to boot, built on the blocking pool.
async fn plan(
    profile: &Profile,
    layout: &Layout,
    configured: &MicroVmImage,
) -> Result<(ShareTable, PathBuf, String, BootImage), SandboxError> {
    let profile = profile.clone();
    let configured = configured.clone();
    let layout = layout.clone();
    let protected = Protected {
        home: profile.home.clone(),
        microvm_state: layout.root().to_path_buf(),
    };
    crate::agent::blocking::call(move || {
        let table = ShareTable::build(&profile, &protected)?;
        let workspace = profile
            .workspace
            .canonicalize()
            .unwrap_or_else(|_| profile.workspace.clone());
        let main = shares::main_checkout(&workspace).ok_or(Refusal::RootSession)?;
        let cwd = profile
            .cwd
            .canonicalize()
            .ok()
            .filter(|cwd| cwd.starts_with(&workspace))
            .map(|cwd| shares::rebase(&workspace, &cwd))
            .unwrap_or_else(|| PathBuf::from(shares::WORKSPACE));
        let boot_image = image::resolve(&configured, &main, &protected, &layout)?;
        Ok::<_, Refusal>((table, main, cwd.to_string_lossy().into_owned(), boot_image))
    })
    .await
    .map_err(|err| SandboxError::Setup(err.to_string()))?
    .map_err(SandboxError::Refused)
}

/// Whole milliseconds since `start`, for log fields.
fn ms(start: Instant) -> u64 {
    ms_of(start.elapsed())
}

fn ms_of(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Which parts of the identity differ, for the log line that explains a reboot.
fn identity_changes(old: &Identity, new: &Identity) -> Vec<&'static str> {
    let mut changed = Vec::new();
    if old.shares != new.shares {
        changed.push("shares");
    }
    if old.egress != new.egress {
        changed.push("egress");
    }
    if old.image != new.image {
        changed.push("image");
    }
    if old.config != new.config {
        changed.push("config");
    }
    changed
}

/// Starts `dockerd` once per boot and waits for `docker info`. The image `CMD`
/// does not run under `create`, so Robi starts it (spike S2).
fn dockerd_script() -> String {
    format!(
        "{SYSTEM_PATH}\n\
         if docker info >/dev/null 2>&1; then exit 0; fi\n\
         setsid dockerd-entrypoint.sh dockerd </dev/null >/var/log/dockerd.log 2>&1 &\n\
         i=0\n\
         while [ $i -lt {DOCKERD_READY_SECONDS} ]; do\n\
         \x20 docker info >/dev/null 2>&1 && exit 0\n\
         \x20 sleep 1\n\
         \x20 i=$((i+1))\n\
         done\n\
         echo 'dockerd did not become ready' >&2\n\
         tail -n 20 /var/log/dockerd.log >&2\n\
         exit 1\n"
    )
}

/// Appends the system directories to the image's `PATH` for the scripts Robi
/// runs itself. `dockerd` lives in `/usr/bin` but shells out to `iptables` in
/// `/usr/sbin`, and an image's `PATH` built for a non-root user often omits the
/// `sbin` directories. The agent's own commands get the image's `PATH` as is.
const SYSTEM_PATH: &str =
    "export PATH=\"${PATH:+$PATH:}/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin\"";

/// Asks `dockerd` to stop, waits for its pid file to go, and flushes.
const QUIESCE_SCRIPT: &str =
    "export PATH=\"${PATH:+$PATH:}/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin\"; \
     pid=$(cat /var/run/docker.pid 2>/dev/null) && kill -TERM \"$pid\" 2>/dev/null; \
     i=0; while [ -e /var/run/docker.pid ] && [ $i -lt 40 ]; do sleep 0.5; i=$((i+1)); done; sync";

/// Runs the command and collects its output under the same caps as the other
/// mechanisms.
#[allow(clippy::too_many_arguments)]
async fn run(
    booted: &Booted,
    session: SessionId,
    command: &str,
    cwd: &str,
    timeout: Duration,
    cancel: CancellationToken,
    tap: Tap,
) -> Result<CommandOutput, SandboxError> {
    let cwd = cwd.to_owned();
    let command = command.to_owned();
    let mut handle = booted
        .vm
        .exec_stream_with("/bin/sh", move |exec| {
            exec.args(["-c", command.as_str()]).cwd(cwd)
        })
        .await
        .map_err(|err| SandboxError::Setup(err.to_string()))?;
    let control = handle.control();
    let limit = OUTPUT_LIMIT / 2;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let (mut truncated, mut killed) = (false, false);
    let mut exit_code = -1;
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = cancel.cancelled(), if !killed => {
                killed = true;
                let _ = control.kill().await;
            }
            _ = &mut deadline, if !killed => {
                killed = true;
                tracing::warn!(
                    %session,
                    timeout_secs = timeout.as_secs(),
                    "a microvm command hit its timeout; killing it"
                );
                let _ = control.kill().await;
            }
            event = handle.recv() => match event {
                Some(ExecEvent::Stdout(bytes)) => {
                    tap.send(OutputStream::Stdout, &bytes);
                    truncated |= push_capped(&mut stdout, &bytes, limit);
                }
                Some(ExecEvent::Stderr(bytes)) => {
                    tap.send(OutputStream::Stderr, &bytes);
                    truncated |= push_capped(&mut stderr, &bytes, limit);
                }
                Some(ExecEvent::Exited { code }) => {
                    exit_code = code;
                    break;
                }
                Some(ExecEvent::Failed(failed)) => {
                    return Err(SandboxError::Setup(format!("the command could not start: {failed:?}")));
                }
                Some(_) => {}
                None => break,
            },
        }
    }
    let stdout = String::from_utf8_lossy(&stdout).into_owned();
    let mut stderr = String::from_utf8_lossy(&stderr).into_owned();
    if killed {
        if !stderr.is_empty() && !stderr.ends_with('\n') {
            stderr.push('\n');
        }
        stderr.push_str("command was killed");
    }
    Ok(CommandOutput {
        exit_code: if killed { -1 } else { exit_code },
        stdout,
        stderr,
        truncated,
        killed,
        cwd: Some(cwd_for_report(booted)),
        notice: None,
    })
}

fn cwd_for_report(_booted: &Booted) -> String {
    shares::WORKSPACE.to_owned()
}

/// Appends up to `limit` bytes, and reports whether any were dropped.
fn push_capped(buffer: &mut Vec<u8>, bytes: &[u8], limit: usize) -> bool {
    let room = limit.saturating_sub(buffer.len());
    let take = room.min(bytes.len());
    buffer.extend_from_slice(&bytes[..take]);
    take < bytes.len()
}

/// The runtime, preflighted once. A failure is not cached: the user may install
/// the runtime and retry without restarting.
async fn ensure_runtime(layout: &Layout) -> Result<Runtime, SandboxError> {
    static READY: OnceLock<Runtime> = OnceLock::new();
    if let Some(runtime) = READY.get() {
        return Ok(runtime.clone());
    }
    let layout = layout.clone();
    let runtime = crate::agent::blocking::call(move || runtime::preflight(&layout, &Probe::host()))
        .await
        .map_err(|err| SandboxError::Setup(err.to_string()))??;
    Ok(READY.get_or_init(|| runtime).clone())
}

/// Points the SDK at the pinned runtime and at Robi's own home. Once per
/// process: microsandbox locks its home when the first sandbox opens.
fn init_sdk(layout: &Layout, runtime: &Runtime) {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        let _ = disk::private_dir(&layout.msb_home());
        std::env::set_var("MSB_HOME", layout.msb_home());
        microsandbox::config::set_sdk_msb_path(&runtime.msb);
        microsandbox::set_libkrunfw_path(&runtime.libkrunfw);
    });
}

/// Stops a VM by name, for the orphan sweep: no handle to it exists any more.
async fn kill_by_name(layout: &Layout, name: &str) {
    let Ok(runtime) = ensure_runtime(layout).await else {
        return;
    };
    init_sdk(layout, &runtime);
    if let Ok(handle) = microsandbox::Sandbox::get(name).await {
        let _ = tokio::time::timeout(STOP_TIMEOUT, handle.kill()).await;
    }
}

/// The session's VM, created on first use.
#[derive(Default)]
pub struct Registry {
    sandboxes: Mutex<HashMap<SessionId, Arc<Sandbox>>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// The process-wide registry, as for the container mechanism.
    pub fn global() -> &'static Registry {
        static GLOBAL: OnceLock<Registry> = OnceLock::new();
        GLOBAL.get_or_init(Registry::new)
    }

    /// `~/.robi/microvm` for the current user, when `HOME` is set.
    pub fn layout(&self) -> Option<Layout> {
        let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
        Some(Layout::for_home(Path::new(&home)))
    }

    async fn get(&self, session: SessionId, layout: Layout) -> Arc<Sandbox> {
        let mut map = self.sandboxes.lock().await;
        Arc::clone(
            map.entry(session)
                .or_insert_with(|| Arc::new(Sandbox::new(session, layout))),
        )
    }

    /// Stops every VM this process owns, on a clean exit. A stop that times out
    /// is logged and does not stop the rest.
    pub async fn shutdown_all(&self) -> usize {
        let mut map = self.sandboxes.lock().await;
        let all: Vec<(SessionId, Arc<Sandbox>)> = map.drain().collect();
        let total = all.len();
        for (session, sandbox) in all {
            if tokio::time::timeout(STOP_TIMEOUT * 2, sandbox.shutdown())
                .await
                .is_err()
            {
                tracing::warn!(%session, "a command was still running; the microvm stays behind");
            }
        }
        total
    }

    /// Session delete, and a worktree made or removed: the VM, its disks, its
    /// `run.pid`, and microsandbox's logs and config for it all go. A session
    /// with no VM is a no-op, which is every session on another mechanism.
    pub async fn release(&self, session: SessionId) {
        let sandbox = self.sandboxes.lock().await.remove(&session);
        if let Some(sandbox) = sandbox {
            sandbox.destroy().await;
        } else if let Some(layout) = self.layout() {
            // A VM left by an earlier process: its files are still the session's.
            if layout.session_dir(session).exists() {
                kill_by_name(&layout, &disk::sandbox_name(session)).await;
                let _ =
                    crate::agent::blocking::call(move || disk::remove_session(&layout, session))
                        .await;
            }
        }
    }

    /// Stops every VM idle for `timeout`. Entries stay.
    pub async fn sweep_idle(&self, timeout: Duration) -> Vec<SessionId> {
        let map = self.sandboxes.lock().await;
        let mut reaped = Vec::new();
        for (session, sandbox) in map.iter() {
            if let Some(idle) = sandbox.reap_if_idle(timeout).await {
                tracing::info!(%session, idle_seconds = idle.as_secs(), "stopped an idle microvm");
                reaped.push(*session);
            }
        }
        reaped
    }
}

/// Runs one command in the session's VM.
///
/// Boxed so the SDK's deep future types stop here: `launch` is awaited inside
/// the recursive worktree merge futures, and the compiler's `Send` check over
/// them overflows without the erasure.
#[allow(clippy::too_many_arguments)]
pub fn launch<'a>(
    registry: &'a Registry,
    profile: &'a Profile,
    command: &'a str,
    cancel: CancellationToken,
    timeout: Duration,
    session: SessionId,
    config: Config,
    tap: Tap,
) -> std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<CommandOutput, SandboxError>> + Send + 'a>,
> {
    Box::pin(async move {
        if command.trim().is_empty() {
            return Err(SandboxError::Setup("command is required".to_owned()));
        }
        let layout = Layout::for_home(&profile.home);
        let sandbox = registry.get(session, layout).await;
        sandbox
            .exec(
                profile,
                command,
                timeout,
                cancel,
                config,
                profile.network,
                tap,
            )
            .await
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_past_the_cap_is_dropped_and_flagged() {
        let mut buffer = Vec::new();
        assert!(!push_capped(&mut buffer, b"abcd", 4));
        assert!(push_capped(&mut buffer, b"e", 4));
        assert_eq!(buffer, b"abcd");
    }

    #[test]
    fn a_frame_crossing_the_cap_is_cut_at_the_cap() {
        let mut buffer = b"ab".to_vec();
        assert!(push_capped(&mut buffer, b"cdef", 4));
        assert_eq!(buffer, b"abcd");
    }

    #[test]
    fn the_dockerd_script_waits_for_docker_info() {
        let script = dockerd_script();
        assert!(script.contains("dockerd-entrypoint.sh dockerd"));
        assert!(script.contains("docker info"));
        assert!(script.contains("setsid"));
        assert!(script.starts_with(SYSTEM_PATH));
        assert!(QUIESCE_SCRIPT.contains("/usr/sbin"));
    }

    #[test]
    fn the_identity_changes_with_each_input() {
        let base = Identity {
            shares: "a".to_owned(),
            egress: Egress::None,
            image: BootImage::Pull("robi/agent-docker:1".to_owned()),
            config: Config::default(),
        };
        let mut shares = base.clone();
        shares.shares = "b".to_owned();
        let mut egress = base.clone();
        egress.egress = Egress::Public;
        let mut image = base.clone();
        image.image = BootImage::Archive {
            path: PathBuf::from("/repo/agent.tar"),
            digest: "b".repeat(64),
            tag: "robi-local/wabc:bbbb".to_owned(),
        };
        let mut rebuilt = image.clone();
        if let BootImage::Archive { tag, .. } = &mut rebuilt.image {
            *tag = "robi-local/wabc:cccc".to_owned();
        }
        let mut config = base.clone();
        config.config.memory_mb += 1;
        assert_ne!(image, rebuilt);
        for changed in [shares, egress, image, config] {
            assert_ne!(base, changed);
        }
        assert_eq!(base, base.clone());
    }

    #[tokio::test]
    async fn a_root_session_is_refused_before_anything_boots() {
        use crate::agent::sandbox::masks::testing::scratch_dir;
        let root = scratch_dir("microvm-launch-root").canonicalize().unwrap();
        let profile = Profile {
            sandboxed: true,
            write: crate::agent::sandbox::WriteAccess::ReadWrite,
            workspace: root.clone(),
            workspace_floor: true,
            home: root.join("home"),
            temp_dir: PathBuf::from("/tmp/robi-call"),
            cwd: root.clone(),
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
        };
        let registry = Registry::new();
        let err = launch(
            &registry,
            &profile,
            "true",
            CancellationToken::new(),
            Duration::from_secs(1),
            SessionId::new(),
            Config::default(),
            Tap::none(),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, SandboxError::Refused(Refusal::RootSession)),
            "{err}"
        );
    }

    #[tokio::test]
    async fn services_are_refused_before_anything_boots() {
        let registry = Registry::new();
        let config = Config {
            service_network: Some("db".to_owned()),
            ..Config::default()
        };
        let profile = crate::agent::sandbox::masks::testing::scratch_dir("microvm-launch-services");
        let profile = Profile {
            sandboxed: true,
            write: crate::agent::sandbox::WriteAccess::ReadWrite,
            workspace: profile.clone(),
            workspace_floor: false,
            home: profile.clone(),
            temp_dir: PathBuf::from("/tmp/robi-call"),
            cwd: profile,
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
        };
        let err = launch(
            &registry,
            &profile,
            "true",
            CancellationToken::new(),
            Duration::from_secs(1),
            SessionId::new(),
            config,
            Default::default(),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, SandboxError::Refused(Refusal::ServicesDeclared)),
            "{err}"
        );
    }

    #[tokio::test]
    async fn an_image_naming_a_host_path_is_refused_before_anything_boots() {
        let registry = Registry::new();
        let config = Config {
            microvm_image: MicroVmImage::Reference("/".to_owned()),
            ..Config::default()
        };
        let profile =
            crate::agent::sandbox::masks::testing::scratch_dir("microvm-launch-image-path");
        let profile = Profile {
            sandboxed: true,
            write: crate::agent::sandbox::WriteAccess::ReadWrite,
            workspace: profile.clone(),
            workspace_floor: false,
            home: profile.clone(),
            temp_dir: PathBuf::from("/tmp/robi-call"),
            cwd: profile,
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
        };
        let err = launch(
            &registry,
            &profile,
            "true",
            CancellationToken::new(),
            Duration::from_secs(1),
            SessionId::new(),
            config,
            Default::default(),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, SandboxError::Refused(Refusal::ImagePath(_))),
            "{err}"
        );
    }
}
