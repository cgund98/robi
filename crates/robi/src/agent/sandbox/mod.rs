//! The OS profile around one `shell` command.
//!
//! The host builds the profile. The child cannot widen it. `robi-core` does
//! not use this module.
//!
//! Three mechanisms run that profile. [`Mechanism::Os`] is Seatbelt on macOS and
//! bubblewrap on Linux, and it is the default. [`Mechanism::Container`] is a
//! gVisor container over the Docker API, available on both platforms.
//! [`Mechanism::MicroVm`] is a libkrun virtual machine with its own Docker. None
//! replaces the others.

mod bwrap;
pub mod container;
mod env;
mod launch;
pub mod masks;
pub mod microvm;
mod profile;
pub mod project_files;
pub mod project_mechanism;
mod seatbelt;
pub mod session_mechanism;
mod tap;

pub use env::{command_env, host_path, install_path_wrappers, login_path, EnvInput};
pub use launch::{run_command, Request};
pub use profile::{
    apply_allow_read, apply_allow_write, apply_deny, classify_path, floor_file_name,
    git_common_dir, hidden_by, parse_rule, push_classified, AccessClass, HideMatcher, NetworkMode,
    ParsedRule, Profile, ProfileError, WriteAccess,
};
pub use seatbelt::seatbelt_policy;
pub use tap::{OutputStream, Tap, TapChunk};

/// Which sandbox runs a command. Defined once, in the container module, so the
/// setting and the dispatch cannot disagree.
pub use container::config::Mechanism;

use std::path::{Path, PathBuf};
use std::time::Duration;

use robi_core::ids::SessionId;
use tokio_util::sync::CancellationToken;

/// Matches `LoopConfig::max_tool_result_bytes`, so the tool result stays under
/// the core's ceiling and still reports truncation itself.
pub const OUTPUT_LIMIT: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub killed: bool,
    /// The directory the command actually ran in, as the sandbox sees it.
    ///
    /// `Some` only for the container mechanism, where the path differs from the
    /// host's. The tool reports it so the model does not have to run `pwd` to
    /// learn where it is, and does not guess a `cd`.
    pub cwd: Option<String>,
    /// A line the tool result should carry, beyond the output. Today: the first
    /// approved call under `microvm` opened the network for the whole session.
    pub notice: Option<String>,
}

/// Everything one call needs beyond the profile.
pub struct Launch<'a> {
    pub profile: &'a Profile,
    pub command: &'a str,
    pub cancel: CancellationToken,
    pub timeout: Duration,
    pub session: SessionId,
    pub mechanism: Mechanism,
    /// Live settings, for the container mechanism's own keys.
    pub settings: Option<&'a dyn crate::domain::settings::store::SettingsStore>,
    /// Whether the workspace acknowledged its `sandbox.toml`.
    pub project_trusted: bool,
    /// The session's containers, reused across calls.
    pub registry: Option<&'a container::Registry>,
    /// The session's microVMs, reused across calls.
    pub microvm_registry: Option<&'a microvm::Registry>,
    /// Where `.robi/sandbox.toml` is read from: the workspace root. A worktree
    /// session's profile names its tree, whose copy of the file is whatever
    /// commit the tree was cut from, and which the agent can edit. `None` reads
    /// the profile's workspace.
    pub project_dir: Option<&'a Path>,
    /// Gets a copy of the output while the command runs. Empty unless the caller
    /// shows live output.
    pub tap: Tap,
}

impl<'a> Launch<'a> {
    pub fn new(
        profile: &'a Profile,
        command: &'a str,
        cancel: CancellationToken,
        timeout: Duration,
        session: SessionId,
    ) -> Self {
        Self {
            profile,
            command,
            cancel,
            timeout,
            session,
            mechanism: Mechanism::Os,
            settings: None,
            project_trusted: false,
            registry: None,
            microvm_registry: None,
            project_dir: None,
            tap: Tap::none(),
        }
    }

    /// Copy the output to `tap` as it is read.
    pub fn with_tap(mut self, tap: Tap) -> Self {
        self.tap = tap;
        self
    }

    /// Where the container config's project layer is read from.
    fn config_dir(&self) -> &Path {
        self.project_dir.unwrap_or(&self.profile.workspace)
    }

    /// Read `.robi/sandbox.toml` from `dir` instead of the profile's workspace.
    pub fn with_project_dir(mut self, dir: &'a Path) -> Self {
        self.project_dir = Some(dir);
        self
    }

    pub fn with_mechanism(mut self, mechanism: Mechanism) -> Self {
        self.mechanism = mechanism;
        self
    }

    /// Attaches the settings the container mechanism resolves from.
    pub fn with_settings(
        mut self,
        settings: Option<&'a dyn crate::domain::settings::store::SettingsStore>,
        project_trusted: bool,
    ) -> Self {
        self.settings = settings;
        self.project_trusted = project_trusted;
        self
    }

    /// Attaches the session registry the container mechanism reuses.
    pub fn with_registry(mut self, registry: &'a container::Registry) -> Self {
        self.registry = Some(registry);
        self
    }

    /// Attaches the session registry the microvm mechanism reuses.
    pub fn with_microvm_registry(mut self, registry: &'a microvm::Registry) -> Self {
        self.microvm_registry = Some(registry);
        self
    }
}

/// Run `command` with `profile` under the selected mechanism.
///
/// The `os` mechanism is a process, so it needs no session. The container
/// mechanism is per session, so it takes the id it was built with.
pub async fn launch(request: Launch<'_>) -> Result<CommandOutput, String> {
    let profile = request.profile;
    if !profile.sandboxed {
        return launch_host(
            profile,
            request.command,
            request.cancel,
            request.timeout,
            request.tap,
        )
        .await;
    }
    match request.mechanism {
        Mechanism::Os => {
            launch_os(
                profile,
                request.command,
                request.cancel,
                request.timeout,
                request.tap,
            )
            .await
        }
        // Isolated: a grant outside the tree is dropped, never mounted.
        Mechanism::Container => {
            let isolated = profile.without_outside_grants();
            launch_container(Launch {
                profile: &isolated,
                ..request
            })
            .await
        }
        Mechanism::MicroVm => {
            let isolated = profile.without_outside_grants();
            launch_microvm(Launch {
                profile: &isolated,
                ..request
            })
            .await
        }
    }
}

/// `/bin/sh` on the host, with no profile. The approved escape hatch.
async fn launch_host(
    profile: &Profile,
    command: &str,
    cancel: CancellationToken,
    timeout: Duration,
    tap: Tap,
) -> Result<CommandOutput, String> {
    run_command(launch::Request {
        argv: vec!["/bin/sh".to_owned(), "-c".to_owned(), command.to_owned()],
        cwd: profile.cwd.clone(),
        env: profile.env.clone(),
        timeout,
        output_limit: OUTPUT_LIMIT,
        cancel,
        tap,
    })
    .await
}

/// Seatbelt or bubblewrap. The default, and unchanged from what shipped.
async fn launch_os(
    profile: &Profile,
    command: &str,
    cancel: CancellationToken,
    timeout: Duration,
    tap: Tap,
) -> Result<CommandOutput, String> {
    let owned = profile.clone();
    let command = command.to_owned();
    let argv = crate::agent::blocking::call(move || launch_argv(&owned, &command)).await??;
    run_command(launch::Request {
        argv,
        cwd: profile.cwd.clone(),
        env: profile.env.clone(),
        timeout,
        output_limit: OUTPUT_LIMIT,
        cancel,
        tap,
    })
    .await
}

async fn launch_container(request: Launch<'_>) -> Result<CommandOutput, String> {
    let Some(registry) = request.registry else {
        return Err(
            "sandbox could not be applied: the container sandbox needs a session registry"
                .to_owned(),
        );
    };
    let config = container::config::resolve(
        request.settings,
        request.config_dir(),
        request.project_trusted,
    )
    .await
    .map_err(|err| format!("sandbox could not be applied: {err}"))?;
    // The dispatch chose this branch from the workspace's effective mechanism
    // (`project_mechanism`), which may differ from the global one `resolve` read.
    let config = container::config::Config {
        mechanism: request.mechanism,
        ..config
    };
    container::launch(
        registry,
        request.profile,
        request.command,
        request.cancel,
        request.timeout,
        request.session,
        config,
        request.tap,
    )
    .await
    .map_err(|err| format!("sandbox could not be applied: {err}"))
}

async fn launch_microvm(request: Launch<'_>) -> Result<CommandOutput, String> {
    let Some(registry) = request.microvm_registry else {
        return Err(
            "sandbox could not be applied: the microvm sandbox needs a session registry".to_owned(),
        );
    };
    let config = container::config::resolve(
        request.settings,
        request.config_dir(),
        request.project_trusted,
    )
    .await
    .map_err(|err| format!("sandbox could not be applied: {err}"))?;
    // As for the container: the dispatch's mechanism, not the global one.
    let config = container::config::Config {
        mechanism: request.mechanism,
        ..config
    };
    microvm::launch(
        registry,
        request.profile,
        request.command,
        request.cancel,
        request.timeout,
        request.session,
        config,
        request.tap,
    )
    .await
    .map_err(|err| format!("sandbox could not be applied: {err}"))
}

fn launch_argv(profile: &Profile, command: &str) -> Result<Vec<String>, String> {
    let shell = vec!["/bin/sh".to_owned(), "-c".to_owned(), command.to_owned()];
    if !profile.sandboxed {
        return Ok(shell);
    }
    if cfg!(target_os = "macos") {
        let policy = seatbelt_policy(profile);
        return Ok(vec![
            "/usr/bin/sandbox-exec".to_owned(),
            "-p".to_owned(),
            policy,
            shell[0].clone(),
            shell[1].clone(),
            shell[2].clone(),
        ]);
    }
    if cfg!(target_os = "linux") {
        return bwrap::command(profile, &shell);
    }
    Err("sandboxed shell is not available on this platform. Set unsandboxed to true to ask the user to approve an unsandboxed command.".to_owned())
}

/// Home-relative trees a sandboxed command may read so language tools resolve.
/// Parent `PATH` entries inside these trees are kept. The list is read-only.
pub const TOOLCHAIN_ROOTS: &[&str] = &[
    ".cargo/bin",
    ".rustup",
    ".local/bin",
    // Python: pyenv, and uv's managed interpreters.
    ".pyenv",
    ".local/share/uv",
    // Go: installed commands, and the SDK from `go install`.
    "go/bin",
    "sdk/go",
    // TypeScript and Node: version managers and package-manager bins.
    ".nvm",
    ".volta",
    ".fnm",
    ".local/share/fnm",
    ".bun",
    ".local/share/pnpm",
    "Library/pnpm",
];

/// Directories a sandboxed command may read so the constructed `PATH` works.
/// Each path is the canonical absolute directory, so a symlink or firmlink
/// matches the path the kernel checks.
pub fn toolchain_reads(home: &Path) -> Vec<PathBuf> {
    TOOLCHAIN_ROOTS
        .iter()
        .filter_map(|name| canonical_dir(&home.join(name)))
        .collect()
}

fn canonical_dir(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        Some(path.canonicalize().unwrap_or_else(|_| path.to_path_buf()))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_session_reads_the_workspace_roots_sandbox_toml() {
        let profile = Profile {
            sandboxed: true,
            write: profile::WriteAccess::ReadWrite,
            workspace: PathBuf::from("/work/app/.robi/worktrees/0193ab12"),
            workspace_floor: false,
            home: PathBuf::from("/home/ada"),
            temp_dir: PathBuf::from("/tmp/robi-call"),
            cwd: PathBuf::from("/work/app/.robi/worktrees/0193ab12"),
            network: profile::NetworkMode::Deny,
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
        let launch = || {
            Launch::new(
                &profile,
                "true",
                CancellationToken::new(),
                Duration::from_secs(1),
                SessionId::new(),
            )
        };
        assert_eq!(launch().config_dir(), profile.workspace.as_path());
        let root = Path::new("/work/app");
        assert_eq!(launch().with_project_dir(root).config_dir(), root);
    }

    #[test]
    fn a_symlinked_toolchain_root_is_the_canonical_directory() {
        let root = std::env::temp_dir().join(format!("robi-toolchain-{}", std::process::id()));
        let home = root.join("home");
        let real = root.join("real-cargo-bin");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::create_dir_all(home.join(".cargo")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, home.join(".cargo/bin")).unwrap();
        #[cfg(not(unix))]
        std::fs::create_dir_all(home.join(".cargo/bin")).unwrap();
        let reads = toolchain_reads(&home);
        let cargo = reads
            .iter()
            .find(|path| path.ends_with(".cargo/bin") || path.ends_with("real-cargo-bin"))
            .expect("cargo bin");
        assert_eq!(cargo, &real.canonicalize().unwrap());
        let _ = std::fs::remove_dir_all(&root);
    }
}
