//! Run a command. Sandboxed calls stay inside the workspace profile.
//! `unsandboxed: true` always waits for approval.
//!
//! A [`ShellAccess::ReadOnly`] instance is the same tool with two policies
//! changed: its schema drops the escalation keys, and its sandbox profile cannot
//! write the workspace or `.git`. The mode decides which instance it gets.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use robi_core::error::ToolError;
use robi_core::tool::{ApprovalDecision, Concurrency, Tool, ToolRun};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::agent::sandbox::{
    apply_allow_read, apply_allow_write, apply_deny, command_env, install_path_wrappers, launch,
    push_classified, toolchain_reads, EnvInput, NetworkMode, Profile, WriteAccess,
};

use super::context::ToolContext;

/// What a shell instance may do. One tool, one schema shape, two policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellAccess {
    /// Ask: the workspace is mounted read-only, so a command that writes fails
    /// inside the sandbox. `write_paths` and `unsandboxed` are not in the
    /// schema at all.
    ReadOnly,
    /// Plan: read-only except `.robi/plans`, which is read-write so the mode can
    /// produce a plan. `write_paths` and `unsandboxed` are still absent.
    PlanReadOnly,
    /// Agent: the workspace is writable inside the sandbox.
    ReadWrite,
}

/// The error a shell call gets when the session's root is gone from disk.
const MISSING_ROOT: &str =
    "the session's worktree is missing from disk; ask the user to send a message to recreate it";

const READ_WRITE_DESCRIPTION: &str = "Run a command in the workspace. The command is sandboxed: it can read and write the workspace, and it cannot read the home directory, secret files, or the network. cwd must stay inside the workspace. Set read_paths or write_paths when it needs one or two paths outside the workspace. Set unsandboxed to true when it needs the home directory, a logged-in CLI, or more than a few outside paths. Set network to unrestricted when it needs the network. Those calls wait for approval. If the sandbox blocks a path, call shell again with that path in read_paths or write_paths, or with unsandboxed set to true.";

const READ_ONLY_DESCRIPTION: &str = "Run a command in the workspace, read-only. The command is sandboxed: it can read the workspace, and it cannot write the workspace or .git, read the home directory, or reach the network. cwd must stay inside the workspace. There is no write_paths and no unsandboxed in this mode: a command that writes a file fails inside the sandbox, so ask the user to switch to Agent if a change is needed. git status, git diff, git log, grep, sed, find, and cat all work. Build and test commands write to target/ and are refused; verify in Agent mode.";

/// The writable shell in a container or microVM session. Those sandboxes mount
/// nothing from the host beyond the session's tree, so there is no
/// `read_paths` or `write_paths`.
const ISOLATED_DESCRIPTION: &str = "Run a command in the workspace. The command runs in an isolated sandbox: it can read and write the workspace, and nothing else on the host is visible to it. cwd must stay inside the workspace. Set unsandboxed to true when it needs the home directory, a logged-in CLI, or any path outside the workspace. Set network to unrestricted when it needs the network. Those calls wait for approval.";

/// Plan mode's shell: read-only except the plans directory, which is the one
/// place a plan may be written.
const PLAN_DESCRIPTION: &str = "Run a command in the workspace, read-only except .robi/plans. The command is sandboxed: it can read the workspace, and the only directory it can write is .robi/plans, where a plan and its TODO.md go. It cannot write the rest of the workspace or .git, read the home directory, or reach the network. cwd must stay inside the workspace. There is no write_paths and no unsandboxed in this mode: a write anywhere but .robi/plans fails inside the sandbox, so ask the user to switch to Agent for any other change. git status, git diff, git log, grep, sed, find, and cat all work. Build and test commands write to target/ and are refused; verify in Agent mode.";

/// The review child's shell. See [`Shell::pinned_os`].
const REVIEW_DESCRIPTION: &str = "Run a command in the project, read-only. The command is sandboxed: it can read the project and its git history, and it cannot write anything, read outside the project, or reach the network. cwd must stay inside the project. git diff, git log, git show, grep, sed, find, and cat all work. Do not run the project's own code, builds, or tests.";

pub struct Shell {
    ctx: Arc<ToolContext>,
    access: ShellAccess,
    /// A container or microVM session: no path grants, so no `read_paths`
    /// or `write_paths`.
    isolated: bool,
    /// See [`Shell::pinned_os`].
    pinned_os: bool,
}

impl Shell {
    pub fn new(ctx: Arc<ToolContext>, access: ShellAccess) -> Self {
        Self {
            ctx,
            access,
            isolated: false,
            pinned_os: false,
        }
    }

    /// The reviewer's shell: the OS sandbox whatever engine the session uses,
    /// and the project with nothing beside it.
    ///
    /// It neither reads nor stores the session's mechanism, so a review cannot
    /// choose a session's sandbox. Session read grants and the host path
    /// settings are not applied. Every deny still is. No call asks for approval:
    /// an unapproved `[files]` allow list is simply not applied.
    pub fn pinned_os(mut self) -> Self {
        debug_assert_eq!(self.access, ShellAccess::ReadOnly);
        self.pinned_os = true;
        self
    }

    /// Drops the path grants for a container or microVM session.
    pub fn isolated(mut self, isolated: bool) -> Self {
        self.isolated = isolated;
        self
    }

    fn read_only(&self) -> bool {
        matches!(
            self.access,
            ShellAccess::ReadOnly | ShellAccess::PlanReadOnly
        )
    }

    /// Plan mode: read-only except `.robi/plans`.
    fn plan_read_only(&self) -> bool {
        self.access == ShellAccess::PlanReadOnly
    }

    /// The schema before an isolated session drops the path grants.
    fn full_parameters(&self) -> Value {
        if self.pinned_os {
            return json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "Shell command to run."},
                    "cwd": {"type": "string", "description": "Working directory inside the project. Defaults to the project root."},
                },
                "required": ["command"],
                "additionalProperties": false
            });
        }
        if self.read_only() {
            return json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string", "description": "Shell command to run."},
                    "cwd": {"type": "string", "description": "Working directory inside the workspace. Defaults to the workspace root."},
                    "read_paths": {"type": "array", "items": {"type": "string"}, "description": "Extra files or directories to read. The user must approve the call."},
                },
                "required": ["command"],
                "additionalProperties": false
            });
        }
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Shell command to run."},
                "cwd": {"type": "string", "description": "Working directory inside the workspace. Defaults to the workspace root."},
                "unsandboxed": {"type": "boolean", "description": "Run without the sandbox. The user must approve the call."},
                "read_paths": {"type": "array", "items": {"type": "string"}, "description": "Extra files or directories to read. The user must approve the call."},
                "write_paths": {"type": "array", "items": {"type": "string"}, "description": "Extra files or directories to write. The user must approve the call."},
                "network": {"type": "string", "enum": ["deny", "unrestricted"], "description": "deny is the default. unrestricted waits for approval and keeps the filesystem sandbox."}
            },
            "required": ["command"],
            "additionalProperties": false
        })
    }
}

#[derive(Debug, Deserialize)]
struct ShellArgs {
    command: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    unsandboxed: bool,
    #[serde(default)]
    read_paths: Vec<String>,
    #[serde(default)]
    write_paths: Vec<String>,
    #[serde(default)]
    network: Option<String>,
}

#[async_trait]
impl Tool for Shell {
    fn name(&self) -> &str {
        "shell"
    }

    fn description(&self) -> &str {
        if self.pinned_os {
            REVIEW_DESCRIPTION
        } else if self.plan_read_only() {
            PLAN_DESCRIPTION
        } else if self.read_only() {
            READ_ONLY_DESCRIPTION
        } else if self.isolated {
            ISOLATED_DESCRIPTION
        } else {
            READ_WRITE_DESCRIPTION
        }
    }

    fn parameters(&self) -> Value {
        let mut schema = self.full_parameters();
        if self.isolated {
            if let Some(properties) = schema["properties"].as_object_mut() {
                properties.remove("read_paths");
                properties.remove("write_paths");
            }
        }
        schema
    }

    fn concurrency(&self) -> Concurrency {
        Concurrency::Exclusive
    }

    async fn requires_approval(&self, args: &Value) -> ApprovalDecision {
        if self.pinned_os {
            return ApprovalDecision::AllowImmediately;
        }
        let Some(args) = super::args::parse_args::<ShellArgs>(args.clone(), &["command"]).ok()
        else {
            return ApprovalDecision::AllowImmediately;
        };
        if args.command.trim().is_empty() {
            return ApprovalDecision::AllowImmediately;
        }
        if network_mode(&args.network).is_err() {
            return ApprovalDecision::AllowImmediately;
        }
        // `execute` refuses path grants in an isolated session; a card for a
        // call that fails anyway asks the user for nothing.
        if self.isolated && (!args.read_paths.is_empty() || !args.write_paths.is_empty()) {
            return ApprovalDecision::AllowImmediately;
        }
        if self.read_only() && args.network.as_deref() == Some("unrestricted") {
            // `execute` refuses it; asking first would be a wasted turn.
            return ApprovalDecision::AllowImmediately;
        }
        if args
            .cwd
            .as_deref()
            .is_some_and(|cwd| self.working_dir(cwd).is_err())
        {
            return ApprovalDecision::AllowImmediately;
        }
        if args
            .read_paths
            .iter()
            .chain(&args.write_paths)
            .any(|path| self.ctx.resolve(path).is_err())
        {
            return ApprovalDecision::AllowImmediately;
        }
        // The workspace's `[files]` table opens floor files, or its `mechanism`
        // differs from the user's, and the user has not approved it yet. The
        // card says so through `approval_reason`. A session that already stored
        // its mechanism has nothing left to approve.
        if self.ctx.workspace_files().await.pending_reason().is_some()
            || self
                .ctx
                .session_mechanism()
                .await
                .pending_reason()
                .is_some()
        {
            return ApprovalDecision::NeedsApproval;
        }
        if self.read_only() {
            // Neither `write_paths` nor `unsandboxed` is in the schema, and
            // `execute` refuses both. A read_path is a read, so the remaining
            // question is the same one the writable shell asks.
            return if args.read_paths.is_empty() {
                ApprovalDecision::AllowImmediately
            } else {
                ApprovalDecision::NeedsApproval
            };
        }
        // `network: "unrestricted"` only needs a card when it would change
        // anything. With `sandbox_network = off` the container already has
        // egress, so prompting would train the user to approve for nothing.
        let network_asks = args.network.as_deref() == Some("unrestricted")
            && self
                .ctx
                .setting_value(crate::domain::settings::keys::SANDBOX_NETWORK)
                .await
                != crate::domain::settings::keys::NETWORK_OFF;
        if args.unsandboxed
            || !args.read_paths.is_empty()
            || !args.write_paths.is_empty()
            || network_asks
        {
            return ApprovalDecision::NeedsApproval;
        }
        ApprovalDecision::AllowImmediately
    }

    async fn approval_reason(&self, args: &Value) -> Option<String> {
        let mechanism = self.ctx.session_mechanism().await;
        let mut parts: Vec<String> = Vec::new();
        parts.extend(mechanism.pending_reason());
        parts.extend(self.ctx.workspace_files().await.pending_reason());
        // A microVM's policy is fixed when it boots, so approving the network for
        // one call opens it for the session. The card has to say so. Approving
        // this card also approves a pending `mechanism`, so it is the intended
        // mechanism that decides.
        let network = args.get("network").and_then(Value::as_str) == Some("unrestricted");
        if network
            && mechanism.intended() == crate::agent::sandbox::container::config::Mechanism::MicroVm
        {
            parts.push(
                "Network access stays open for the rest of this session, not just this call. \
                 The host, private ranges, and cloud metadata stay unreachable."
                    .to_owned(),
            );
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n"))
        }
    }

    async fn execute(&self, args: Value, run: ToolRun) -> Result<Value, ToolError> {
        if run.cancel.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
        let args = super::args::parse_args::<ShellArgs>(args, &["command"])?;
        let command = args.command.trim();
        if command.is_empty() {
            return Err(ToolError::InvalidArgs("command is required".into()));
        }
        if self.isolated && (!args.read_paths.is_empty() || !args.write_paths.is_empty()) {
            return Err(ToolError::InvalidArgs(
                "this session's sandbox is isolated: read_paths and write_paths are not available. \
                 Set unsandboxed to true for a path outside the workspace."
                    .into(),
            ));
        }
        if self.pinned_os && !args.read_paths.is_empty() {
            return Err(ToolError::InvalidArgs(
                "a review reads the project only: read_paths is not available".into(),
            ));
        }
        if self.read_only() {
            // Refuse the escalation keys outright. The OS profile is the real
            // boundary, but a property the tool accepts and then ignores is a
            // wasted turn.
            if args.unsandboxed || !args.write_paths.is_empty() {
                return Err(ToolError::InvalidArgs(
                    "this mode is read-only: write_paths and unsandboxed are not available. \
                     Ask the user to switch to Agent mode for a write."
                        .into(),
                ));
            }
            if args.network.as_deref() == Some("unrestricted") {
                return Err(ToolError::InvalidArgs(
                    "this mode is read-only: network is restricted to deny".into(),
                ));
            }
        }
        let network = network_mode(&args.network).map_err(ToolError::InvalidArgs)?;
        if !args.unsandboxed {
            let files = self.ctx.workspace_files().await;
            if let Some(error) = &files.error {
                return Err(ToolError::Failed(format!(
                    "sandbox could not be applied: {error}"
                )));
            }
            // The approval covers what the card showed. A list or a mechanism
            // edited since has a different reason, stays unapproved, and the
            // files stay masked or the global mechanism stays. The card may hold
            // several reasons, so each is looked for in it.
            let shown = run.approval_reason.as_deref().unwrap_or_default();
            if let Some(reason) = files.pending_reason() {
                if shown.contains(reason.as_str()) {
                    self.ctx.grant_workspace_files(&files.digest).await?;
                }
            }
            if !self.pinned_os {
                let mechanism = self.ctx.session_mechanism().await;
                if let Some(error) = mechanism.workspace().and_then(|w| w.error.as_ref()) {
                    return Err(ToolError::Failed(stored_refusal(
                        format!("sandbox could not be applied: {error}"),
                        mechanism.is_stored(),
                    )));
                }
                // Approving the card is what lets the declared mechanism apply.
                // The value itself is stored by the launch, once the call really
                // runs, so a session that never runs a command stores nothing.
                if let (Some(workspace), Some(reason)) =
                    (mechanism.workspace(), mechanism.pending_reason())
                {
                    if shown.contains(reason.as_str()) {
                        self.ctx
                            .grant_workspace_mechanism(&workspace.digest)
                            .await?;
                    }
                }
            }
        }
        // A session's worktree deleted under a running session leaves its root
        // missing. The next send makes it again; recreating inside a tool call
        // would run setup mid-turn.
        let root_exists = {
            let root = self.ctx.root.clone();
            crate::agent::blocking::call(move || root.is_dir())
                .await
                .unwrap_or(true)
        };
        if !root_exists {
            return Err(ToolError::Failed(MISSING_ROOT.into()));
        }
        let cwd = match &args.cwd {
            Some(cwd) => self.working_dir(cwd)?,
            None => self.ctx.root.clone(),
        };
        let home = crate::agent::workspace::user_home()
            .map_err(|err| ToolError::Failed(err.to_string()))?;
        let unsandboxed = args.unsandboxed;
        let (home, temp_dir, toolchain) = crate::agent::blocking::call(move || {
            let home = home.canonicalize().unwrap_or(home);
            let temp_dir = private_temp().map_err(|err| err.to_string())?;
            let toolchain = if unsandboxed {
                Vec::new()
            } else {
                toolchain_reads(&home)
            };
            Ok::<_, String>((home, temp_dir, toolchain))
        })
        .await
        .map_err(ToolError::Failed)?
        .map_err(ToolError::Failed)?;
        let temp_guard = TempDir(temp_dir.clone());
        // Plan mode may write one directory. Create it before the profile is
        // built: bubblewrap cannot bind a path that does not exist, and the model
        // is told to `mkdir -p` only below this root.
        let extra_writes = if let Some(plans) = plan_directory(self.access, &self.ctx.root) {
            let create = plans.clone();
            let resolved = crate::agent::blocking::call(move || -> Result<PathBuf, String> {
                std::fs::create_dir_all(&create)
                    .map_err(|err| format!("create {}: {err}", create.display()))?;
                Ok(create.canonicalize().unwrap_or(create))
            })
            .await
            .map_err(ToolError::Failed)?
            .map_err(ToolError::Failed)?;
            vec![resolved]
        } else {
            Vec::new()
        };
        let session = self
            .ctx
            .sessions
            .get_chat_session(self.ctx.session_id)
            .await
            .map_err(|err| ToolError::Failed(err.to_string()))?;
        let mut profile = Profile {
            sandboxed: !args.unsandboxed,
            write: if self.read_only() {
                WriteAccess::ReadOnly
            } else {
                WriteAccess::ReadWrite
            },
            workspace: self.ctx.root.clone(),
            // A session in its own worktree sees every file in it.
            workspace_floor: !self.ctx.in_worktree(),
            home: home.clone(),
            temp_dir: temp_dir.clone(),
            cwd,
            network,
            env: Vec::new(),
            toolchain_reads: toolchain,
            wide_reads: Vec::new(),
            wide_writes: Vec::new(),
            extra_writes,
            protected_read_files: Vec::new(),
            protected_write_files: Vec::new(),
            protected_read_dirs: Vec::new(),
            protected_write_dirs: Vec::new(),
            deny_reads: Vec::new(),
            deny_writes: Vec::new(),
            hide_patterns: Vec::new(),
        };
        // The path settings (`path_allow_*`, `path_entries`, `[paths]`) name host
        // toolchains and caches, so only the OS sandbox gets them. A container or
        // microVM runs its image's toolchain, and the mechanism decided below is
        // the one this check reads.
        let on_host = !profile.sandboxed
            || self.pinned_os
            || self.ctx.session_mechanism().await.effective()
                == crate::agent::sandbox::container::config::Mechanism::Os;
        // A review gets the project and nothing the user opened beside it.
        let host_paths = on_host && !self.pinned_os;
        if profile.sandboxed {
            // First: a grant below is classified against these, so a granted
            // file a pattern hides is opened after the floor, like `.env`.
            profile.hide_patterns = self.ctx.hide_patterns().await;
            // Other sessions' worktrees, for a session in the workspace root.
            for path in crate::agent::worktree::other_session_denies(
                &self.ctx.root,
                &self.ctx.workspace_root,
            ) {
                profile.deny_reads.push(path.clone());
                profile.deny_writes.push(path);
            }
            let granted: &[String] = if self.pinned_os {
                &[]
            } else {
                &session.path_rules.allow_read
            };
            for pattern in granted {
                apply_allow_read(pattern, &self.ctx.root, &home, &mut profile)
                    .map_err(|err| ToolError::Failed(err.to_string()))?;
            }
            for pattern in &session.path_rules.deny_read {
                apply_deny(pattern, &self.ctx.root, true, &mut profile)
                    .map_err(|err| ToolError::Failed(err.to_string()))?;
            }
            for pattern in &session.path_rules.deny_write {
                apply_deny(pattern, &self.ctx.root, false, &mut profile)
                    .map_err(|err| ToolError::Failed(err.to_string()))?;
            }
            let mut configured = session.path_rules.clone();
            configured.allow_read.clear();
            configured.allow_write.clear();
            self.ctx
                .append_configured_allows(&mut configured, host_paths)
                .await;
            for pattern in &configured.allow_read {
                apply_allow_read(pattern, &self.ctx.root, &home, &mut profile)
                    .map_err(|err| ToolError::Failed(err.to_string()))?;
            }
            for pattern in &configured.allow_write {
                apply_allow_write(pattern, &self.ctx.root, &home, &mut profile)
                    .map_err(|err| ToolError::Failed(err.to_string()))?;
            }
            // `[files].hide`, appended to the deny lists by the same call.
            for pattern in &configured.deny_read {
                apply_deny(pattern, &self.ctx.root, true, &mut profile)
                    .map_err(|err| ToolError::Failed(err.to_string()))?;
            }
            for pattern in &configured.deny_write {
                apply_deny(pattern, &self.ctx.root, false, &mut profile)
                    .map_err(|err| ToolError::Failed(err.to_string()))?;
            }
            for path in &args.read_paths {
                let resolved = self.ctx.resolve(path)?;
                push_classified(resolved.absolute, &home, true, &mut profile);
            }
            for path in &args.write_paths {
                let resolved = self.ctx.resolve(path)?;
                push_classified(resolved.absolute, &home, false, &mut profile);
            }
        }
        let extra_path = if host_paths {
            self.ctx.path_entries().await
        } else {
            String::new()
        };
        let path_bin = if profile.sandboxed && on_host {
            let temp_dir = temp_dir.clone();
            let home = home.clone();
            let extra_path = extra_path.clone();
            crate::agent::blocking::call(move || {
                install_path_wrappers(&temp_dir, &home, &extra_path)
            })
            .await
            .ok()
            .flatten()
        } else {
            None
        };
        let path_prefix = path_bin
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        // An unsandboxed command runs on the host with the user's own `PATH`:
        // this process's, plus what the login shell adds when Robi was not
        // started from a terminal. Cached after the first call.
        let login_path = if profile.sandboxed {
            String::new()
        } else {
            crate::agent::blocking::call(crate::agent::sandbox::login_path)
                .await
                .unwrap_or_default()
        };
        profile.env = command_env(&EnvInput {
            home: &home,
            workspace: &self.ctx.root,
            temp_dir: &temp_dir,
            sandboxed: profile.sandboxed,
            parent_path: &std::env::var("PATH").unwrap_or_default(),
            login_path: &login_path,
            extra_path: &extra_path,
            path_prefix: &path_prefix,
            lang: std::env::var("LANG").ok().as_deref(),
            user: std::env::var("USER").ok().as_deref(),
        });
        let timeout_seconds = self
            .ctx
            .bounded_u32(
                crate::domain::settings::keys::TOOL_TIMEOUT_SECONDS,
                crate::domain::settings::keys::DEFAULT_TIMEOUT_SECONDS
                    .parse()
                    .unwrap_or(120),
                crate::domain::settings::keys::TIMEOUT_LIMIT_SECONDS,
            )
            .await;
        let timeout = std::time::Duration::from_secs(u64::from(timeout_seconds));
        // The mechanism is the only sandbox setting the dispatch needs, and it is
        // read here so the container path is skipped entirely when it is `os`.
        // Live output for the shell card. Only when someone listens: a headless
        // run or a test pays nothing for it.
        let (tap, forwarder) = if run.report.wants_output() {
            let (tap, handle) = super::live_output::start(Arc::clone(&run.report));
            (tap, Some(handle))
        } else {
            (crate::agent::sandbox::Tap::none(), None)
        };
        let request = crate::agent::sandbox::Launch::new(
            &profile,
            command,
            run.cancel,
            timeout,
            self.ctx.session_id,
        )
        .with_tap(tap);
        // The session's mechanism, stored or decided now. A sandboxed call is
        // what fixes it: a Default session stores `effective()` after the card
        // above was answered, so every later turn reads the row instead of the
        // setting. An unsandboxed call stores nothing, since it runs no sandbox.
        let session_mechanism = self.ctx.session_mechanism().await;
        let stored = session_mechanism.is_stored() && !self.pinned_os;
        let mechanism = if self.pinned_os {
            crate::agent::sandbox::container::config::Mechanism::Os
        } else if profile.sandboxed {
            match session_mechanism {
                // Already decided: do not touch the row.
                mechanism @ crate::agent::sandbox::session_mechanism::SessionMechanism::Stored(
                    _,
                ) => mechanism.effective(),
                pending => {
                    let default = pending.effective();
                    self.ctx.store_session_mechanism(default).await?
                }
            }
        } else {
            // Never used: `launch` sends an unsandboxed call to the host before
            // it reads the mechanism.
            self.ctx.workspace_mechanism().await.effective()
        };
        let request = {
            // A project file is opt-in: `sandbox_project_files` must be on before a
            // checked-in `sandbox.toml` can name an image or widen egress.
            let project_files_on = self
                .ctx
                .setting_value(crate::domain::settings::keys::SANDBOX_PROJECT_FILES)
                .await
                == crate::domain::settings::keys::PROJECT_FILES_ON;
            request
                .with_settings(self.ctx.settings.as_deref(), project_files_on)
                .with_project_dir(&self.ctx.workspace_root)
                .with_mechanism(mechanism)
                .with_registry(crate::agent::sandbox::container::Registry::global())
                .with_microvm_registry(crate::agent::sandbox::microvm::Registry::global())
        };
        let launched = launch(request).await;
        // The tap closed when the command finished. Waiting here sends the last
        // chunk before the result is stored, so the preview never trails it.
        if let Some(forwarder) = forwarder {
            let _ = forwarder.await;
        }
        let output = launched.map_err(|err| ToolError::Failed(stored_refusal(err, stored)))?;
        drop(temp_guard);
        let mut payload = json!({
            "exit_code": output.exit_code,
            "stdout": output.stdout,
            "stderr": output.stderr,
            "truncated": output.truncated,
            "sandboxed": profile.sandboxed,
        });
        // The container sandbox runs commands in `/workspace`, not at the host
        // path. Reporting where the command ran is what stops a `cd` on every
        // call: the model can see it already starts there.
        if let Some(cwd) = &output.cwd {
            payload["cwd"] = json!(cwd);
        }
        // Said once, by the call that opened the network for the session.
        if let Some(notice) = &output.notice {
            payload["notice"] = json!(notice);
        }
        if profile.sandboxed {
            if let Some(hint) = blocked_hint(
                &output.stderr,
                &self.ctx.root,
                self.isolated,
                &profile.hide_patterns,
            ) {
                let hint = if self.pinned_os {
                    "The sandbox blocked a path. A review reads the project only and writes nothing. Continue without it."
                        .to_owned()
                } else if self.plan_read_only() {
                    format!(
                        "{hint} This mode is read-only except `.robi/plans`: only a plan file may be written there. Ask the user to switch to Agent for any other change."
                    )
                } else if self.read_only() {
                    format!(
                        "{hint} This mode is read-only: ask the user to switch to Agent for a change."
                    )
                } else {
                    hint
                };
                payload["hint"] = json!(hint);
            }
        }
        Ok(payload)
    }
}

/// Plan mode's one writable directory: the session root's `.robi/plans`.
///
/// The session root, not the main checkout. The tool description promises
/// `.robi/plans` relative to `cwd`, and under `microvm` the guest sees only the
/// session root, at `/workspace`. A directory in the main checkout was
/// unreachable there, so plan mode could not write at all in a worktree session.
/// In a root session the two paths are the same. A plan made in a worktree lives
/// with that tree, which is what `include = [".robi/plans"]` seeds for the next
/// one.
fn plan_directory(access: ShellAccess, root: &std::path::Path) -> Option<PathBuf> {
    (access == ShellAccess::PlanReadOnly).then(|| root.join(".robi").join("plans"))
}

/// A refusal that tells the user to change `sandbox_mechanism` is stale advice
/// once this session's mechanism is stored: the setting only applies to sessions
/// that have not run a sandboxed command yet. Say what does work instead.
///
/// Only messages that name the setting are touched. A refusal about a missing
/// runtime or a share it cannot export already has its own remedy.
fn stored_refusal(message: String, stored: bool) -> String {
    const NAMES_SETTING: &str = "sandbox_mechanism";
    if !stored || !message.contains(NAMES_SETTING) {
        return message;
    }
    format!(
        "{message} That setting no longer applies to this session, whose sandbox is fixed: \
         start a new session with a different sandbox instead."
    )
}

fn network_mode(network: &Option<String>) -> Result<NetworkMode, String> {
    match network.as_deref() {
        None | Some("deny") => Ok(NetworkMode::Deny),
        Some("unrestricted") => Ok(NetworkMode::Unrestricted),
        Some(other) => Err(format!("network must be deny or unrestricted, got {other}")),
    }
}

fn working_dir_in(root: &std::path::Path, argument: &str) -> Result<PathBuf, ToolError> {
    let home =
        crate::agent::workspace::user_home().map_err(|err| ToolError::Failed(err.to_string()))?;
    let resolved = crate::agent::workspace::resolve_path(root, argument, &home)
        .map_err(|err| ToolError::Failed(format!("{err}: {argument}")))?;
    if resolved.relative.starts_with("..") || PathBuf::from(&resolved.relative).is_absolute() {
        return Err(ToolError::Failed(format!(
            "cwd is outside the workspace: {argument}"
        )));
    }
    Ok(resolved.absolute)
}

impl Shell {
    fn working_dir(&self, argument: &str) -> Result<PathBuf, ToolError> {
        working_dir_in(&self.ctx.root, argument)
    }
}

fn private_temp() -> std::io::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!(
        "robi-shell-{}-{}",
        std::process::id(),
        uuid::Uuid::now_v7().simple()
    ));
    std::fs::create_dir_all(&dir)?;
    dir.canonicalize()
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let path = std::mem::take(&mut self.0);
        if path.as_os_str().is_empty() {
            return;
        }
        let remove = move || {
            let _ = std::fs::remove_dir_all(&path);
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            // Detach the blocking cleanup task; we cannot await inside `Drop`.
            std::mem::drop(tokio::task::spawn_blocking(remove));
        } else {
            remove();
        }
    }
}

fn blocked_hint(
    stderr: &str,
    root: &std::path::Path,
    isolated: bool,
    hide_patterns: &[crate::domain::settings::hide::HidePattern],
) -> Option<String> {
    let mut paths = Vec::new();
    for line in stderr.lines() {
        if !(line.contains("Operation not permitted") || line.contains("Permission denied")) {
            continue;
        }
        if let Some(path) = path_in_denial(line) {
            if !paths.iter().any(|existing| existing == &path) {
                paths.push(path);
            }
        }
    }
    if paths.is_empty()
        && !stderr.contains("Operation not permitted")
        && !stderr.contains("Permission denied")
    {
        return None;
    }
    let retry = if isolated {
        "This session's sandbox is isolated and shows only the workspace. Set unsandboxed to true if the command needs that path; that call waits for approval."
    } else {
        "Call shell again with that path in read_paths or write_paths, or set unsandboxed to true. Those calls wait for approval."
    };
    if paths.is_empty() {
        return Some(format!("The sandbox blocked a path. {retry}"));
    }
    let mut hint = format!("The sandbox blocked {}. {retry}", paths.join(", "));
    // A floor file is hidden on purpose. The durable fix for a project that
    // needs one is the `[files]` table, which the user approves once.
    let floor: Vec<String> = paths
        .iter()
        .filter(|path| crate::agent::sandbox::floor_file_name(std::path::Path::new(path)))
        .map(|path| workspace_relative_hint(path, root))
        .collect();
    if !floor.is_empty() {
        hint.push_str(&format!(
            " {} is hidden by the sandbox floor. To open it for this workspace, ask the user to add it to [files].allow_read in .robi/sandbox.toml.",
            floor.join(", ")
        ));
    }
    // A path the user's own hide patterns name. Checked on the path as the user
    // writes it, so `/workspace/...` in the container matches too.
    let hidden: Vec<String> = paths
        .iter()
        .filter(|path| !crate::agent::sandbox::floor_file_name(std::path::Path::new(path)))
        .map(|path| workspace_relative_hint(path, root))
        .filter(|relative| {
            crate::agent::sandbox::hidden_by(hide_patterns, std::path::Path::new(relative), root)
        })
        .collect();
    if !hidden.is_empty() {
        hint.push_str(&format!(
            " {} is hidden on purpose by the user's path_deny setting or this workspace's [files].hide. Do not work around it; ask the user if the command needs it.",
            hidden.join(", ")
        ));
    }
    Some(hint)
}

/// A blocked path as the user would write it in `[files]`: relative to the
/// workspace on the host, or to `/workspace` in the container.
fn workspace_relative_hint(path: &str, root: &std::path::Path) -> String {
    let as_path = std::path::Path::new(path);
    for base in [root, std::path::Path::new("/workspace")] {
        if let Ok(relative) = as_path.strip_prefix(base) {
            if !relative.as_os_str().is_empty() {
                return relative.display().to_string();
            }
        }
    }
    path.to_owned()
}

fn path_in_denial(line: &str) -> Option<String> {
    for word in line.split_whitespace() {
        let word = word.trim_matches(|ch| matches!(ch, ':' | ',' | '\'' | '"'));
        if word.starts_with('/') {
            return Some(word.to_owned());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sandbox::container::config::Mechanism;
    use crate::agent::tools::test_harness::harness;
    use tokio_util::sync::CancellationToken;

    #[tokio::test]
    async fn a_plain_command_does_not_ask_and_an_unsandboxed_one_does() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::ReadWrite);
        assert_eq!(
            tool.requires_approval(&json!({"command": "echo hi"})).await,
            ApprovalDecision::AllowImmediately
        );
        assert_eq!(
            tool.requires_approval(&json!({"command": "echo hi", "unsandboxed": true}))
                .await,
            ApprovalDecision::NeedsApproval
        );
        assert_eq!(
            tool.requires_approval(
                &json!({"command": "curl example.com", "network": "unrestricted"})
            )
            .await,
            ApprovalDecision::NeedsApproval
        );
        assert_eq!(
            tool.requires_approval(&json!({"command": "echo hi", "read_paths": ["/etc/hosts"]}))
                .await,
            ApprovalDecision::NeedsApproval
        );
    }

    #[tokio::test]
    async fn a_bad_argument_does_not_ask() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::ReadWrite);
        assert_eq!(
            tool.requires_approval(&json!({"command": ""})).await,
            ApprovalDecision::AllowImmediately
        );
        assert_eq!(
            tool.requires_approval(&json!({"command": "echo", "network": "allow"}))
                .await,
            ApprovalDecision::AllowImmediately
        );
        assert_eq!(
            tool.requires_approval(&json!({"command": "echo", "cwd": "/etc"}))
                .await,
            ApprovalDecision::AllowImmediately
        );
    }

    #[tokio::test]
    async fn echo_runs_in_the_sandbox() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::ReadWrite);
        let result = tool
            .execute(
                json!({"command": "echo hi"}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_eq!(result["stdout"], "hi\n");
        assert_eq!(result["exit_code"], 0);
        assert_eq!(result["sandboxed"], true);
        assert_eq!(result["truncated"], false);
    }

    #[derive(Default)]
    struct Watching(std::sync::Mutex<Vec<robi_core::tool::OutputTail>>);

    #[async_trait::async_trait]
    impl robi_core::tool::ToolReporter for Watching {
        async fn subagent(&self, _snapshot: robi_core::message::SubagentSnapshot) {}

        fn wants_output(&self) -> bool {
            true
        }

        async fn output(&self, tail: robi_core::tool::OutputTail) {
            self.0.lock().unwrap().push(tail);
        }
    }

    #[tokio::test]
    async fn output_reaches_the_reporter_before_the_result_returns() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::ReadWrite);
        let watching = Arc::new(Watching::default());
        let mut run = ToolRun::new(CancellationToken::new());
        run.report = watching.clone();
        let result = tool
            .execute(json!({"command": "echo one; echo two >&2"}), run)
            .await
            .unwrap();
        assert_eq!(result["stdout"], "one\n");
        let tails = watching.0.lock().unwrap().clone();
        let last = tails.last().expect("a snapshot before the result");
        assert_eq!(last.text, "one\ntwo\n");
        assert_eq!(last.total_bytes, 8);
        assert!(!last.cut);
    }

    #[tokio::test]
    async fn a_cwd_outside_the_workspace_is_refused() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::ReadWrite);
        let err = tool
            .execute(
                json!({"command": "echo hi", "cwd": "/etc"}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("outside the workspace"), "{err}");
    }

    #[tokio::test]
    async fn the_path_denys_the_home_directory() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::ReadWrite);
        let home = crate::agent::workspace::user_home().unwrap();
        let result = tool
            .execute(
                json!({"command": format!("ls {}", home.display())}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_ne!(result["exit_code"], 0);
        assert_eq!(result["sandboxed"], true);
    }

    /// S9: Plan mode's shell writes `.robi/plans` and nothing else.
    #[tokio::test]
    async fn plan_mode_writes_a_plan_directory_and_nothing_else() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::PlanReadOnly);
        let write = "mkdir -p .robi/plans/ship-mode-registry && \
             printf '*\\n' > .robi/plans/.gitignore && \
             printf '# Ship\\n' > .robi/plans/ship-mode-registry/PLAN.md && \
             printf '# TODO\\n\\n- [ ] One\\n' > .robi/plans/ship-mode-registry/TODO.md";
        let result = tool
            .execute(
                json!({ "command": write }),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_eq!(result["exit_code"], 0, "{result}");
        assert!(harness
            .root
            .join(".robi/plans/ship-mode-registry/TODO.md")
            .is_file());
        assert!(harness.root.join(".robi/plans/.gitignore").is_file());

        // A second, differently named plan directory: the allow is the whole
        // directory, not one file, and it is recursive.
        let second = tool
            .execute(
                json!({"command": "mkdir -p .robi/plans/drop-plan-column/notes && printf 'x\\n' > .robi/plans/drop-plan-column/notes/draft.md"}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_eq!(second["exit_code"], 0, "{second}");

        for command in [
            "printf 'x\\n' > src/robi-leak.rs",
            "printf 'x\\n' > notes.txt",
            "printf 'x\\n' > .git/robi-leak",
            "mkdir -p .robi/plans-evil && printf 'x\\n' > .robi/plans-evil/x.md",
        ] {
            let refused = tool
                .execute(
                    json!({ "command": command }),
                    ToolRun::new(CancellationToken::new()),
                )
                .await
                .unwrap();
            assert_ne!(refused["exit_code"], 0, "{command} should be refused");
        }
        assert!(!harness.root.join("src/robi-leak.rs").exists());
        assert!(!harness.root.join("notes.txt").exists());
        assert!(!harness.root.join(".git/robi-leak").exists());
        assert!(!harness.root.join(".robi/plans-evil").exists());

        let hint = tool
            .execute(
                json!({"command": "printf 'x\\n' > notes.txt"}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap();
        let hint = hint["hint"].as_str().unwrap_or_default();
        assert!(hint.contains(".robi/plans"), "{hint}");
    }

    /// S9: Agent mode edits plan files like any other workspace file.
    #[tokio::test]
    async fn agent_mode_writes_plan_files() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::ReadWrite);
        let result = tool
            .execute(
                json!({"command": "mkdir -p .robi/plans/ship-mode-registry && printf '*\\n' > .robi/plans/.gitignore && printf -- '- [ ] One\\n' > .robi/plans/ship-mode-registry/TODO.md && printf -- '- [x] One\\n' > .robi/plans/ship-mode-registry/TODO.md"}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_eq!(result["exit_code"], 0, "{result}");
        let todo =
            std::fs::read_to_string(harness.root.join(".robi/plans/ship-mode-registry/TODO.md"))
                .unwrap();
        assert_eq!(todo, "- [x] One\n");
    }

    /// A context over the harness workspace with a live settings store and
    /// project files switched on.
    async fn files_context(
        harness: &crate::agent::tools::test_harness::Harness,
        project_file: &str,
    ) -> (
        Arc<ToolContext>,
        Arc<dyn crate::domain::settings::store::SettingsStore>,
    ) {
        use crate::domain::settings::{keys, memory::MemorySettingsStore, store::SettingsStore};
        let store: Arc<dyn SettingsStore> = Arc::new(MemorySettingsStore::new());
        store
            .set(
                keys::SANDBOX_PROJECT_FILES,
                keys::PROJECT_FILES_ON.to_owned(),
                false,
            )
            .await
            .unwrap();
        std::fs::create_dir_all(harness.root.join(".robi")).unwrap();
        std::fs::write(harness.root.join(".robi/sandbox.toml"), project_file).unwrap();
        let ctx = Arc::new(ToolContext {
            session_id: harness.ctx.session_id,
            root: harness.ctx.root.clone(),
            workspace_root: harness.ctx.root.clone(),
            sessions: Arc::clone(&harness.ctx.sessions),
            originals: None,
            settings: Some(Arc::clone(&store)),
        });
        (ctx, store)
    }

    fn approved(reason: Option<String>) -> ToolRun {
        let mut run = ToolRun::new(CancellationToken::new());
        run.approval_reason = reason;
        run
    }

    #[tokio::test]
    async fn a_files_allow_list_waits_for_approval_and_names_the_files() {
        let harness = harness().await;
        std::fs::write(harness.root.join(".env.local"), "TOKEN=from-env-local\n").unwrap();
        let (ctx, _) = files_context(&harness, "[files]\nallow_read = [\".env.local\"]\n").await;
        let tool = Shell::new(ctx, ShellAccess::ReadWrite);
        let args = json!({"command": "cat .env.local"});

        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::NeedsApproval
        );
        let reason = tool.approval_reason(&args).await.expect("a reason");
        assert!(reason.contains("read        .env.local"), "{reason}");

        // Run without that approval: the file stays masked, nothing is recorded.
        let unapproved = tool.execute(args.clone(), approved(None)).await.unwrap();
        assert!(
            !unapproved["stdout"]
                .as_str()
                .unwrap_or_default()
                .contains("from-env-local"),
            "{unapproved}"
        );
        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::NeedsApproval
        );

        // The approved run opens it and records the list, so the next call
        // does not ask.
        let opened = tool
            .execute(args.clone(), approved(Some(reason)))
            .await
            .unwrap();
        assert!(
            opened["stdout"]
                .as_str()
                .unwrap_or_default()
                .contains("from-env-local"),
            "{opened}"
        );
        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::AllowImmediately
        );
        assert_eq!(tool.approval_reason(&args).await, None);
    }

    fn stdout(output: &serde_json::Value) -> String {
        output["stdout"].as_str().unwrap_or_default().to_owned()
    }

    #[tokio::test]
    async fn path_deny_patterns_hide_files_and_a_grant_opens_one() {
        use crate::domain::settings::keys;
        let harness = harness().await;
        let root = harness.root.clone();
        for (path, body) in [
            ("conf/db.secret", "from-secret"),
            ("app/vault/key.txt", "from-vault"),
            ("config/prod.yml", "from-prod"),
            ("app/config/prod.yml", "nested-prod"),
            ("conf/ok.txt", "from-ok"),
        ] {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), body).unwrap();
        }
        let (ctx, store) = files_context(&harness, "").await;
        store
            .set(
                keys::PATH_DENY,
                "*.secret\nvault/\nconfig/prod.yml".to_owned(),
                false,
            )
            .await
            .unwrap();
        let tool = Shell::new(Arc::clone(&ctx), ShellAccess::ReadWrite);
        let cat = |path: &str| json!({"command": format!("cat {path}")});
        for (path, body) in [
            ("conf/db.secret", "from-secret"),
            ("app/vault/key.txt", "from-vault"),
            ("config/prod.yml", "from-prod"),
        ] {
            let output = tool.execute(cat(path), approved(None)).await.unwrap();
            assert!(!stdout(&output).contains(body), "{path}: {output}");
            assert_eq!(output["sandboxed"], true);
        }
        // Anchored: the same name elsewhere is ordinary content.
        let nested = tool
            .execute(cat("app/config/prod.yml"), approved(None))
            .await
            .unwrap();
        assert_eq!(stdout(&nested), "nested-prod", "{nested}");
        let ok = tool
            .execute(cat("conf/ok.txt"), approved(None))
            .await
            .unwrap();
        assert_eq!(stdout(&ok), "from-ok", "{ok}");

        // A grant opens one hidden file, as it does `.env`.
        let granted = tool
            .execute(
                json!({"command": "cat conf/db.secret", "read_paths": ["conf/db.secret"]}),
                approved(None),
            )
            .await
            .unwrap();
        assert_eq!(stdout(&granted), "from-secret", "{granted}");

        // The read tools agree with the sandbox.
        let filter = ctx.filter().await.unwrap();
        assert!(!filter.allows_read("conf/db.secret"));
        assert!(!filter.allows_read("app/vault/key.txt"));
        assert!(!filter.allows_read("config/prod.yml"));
        assert!(filter.allows_read("app/config/prod.yml"));
        assert!(filter.allows_read("conf/ok.txt"));
    }

    #[tokio::test]
    async fn a_path_deny_path_is_denied_in_every_session() {
        use crate::domain::settings::keys;
        let harness = harness().await;
        let root = harness.root.canonicalize().unwrap();
        let tree = root.join(".robi/worktrees/0193ab12");
        for dir in [root.join("private"), tree.join("private")] {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("a.txt"), "from-private").unwrap();
        }
        std::fs::write(root.join("open.txt"), "from-open").unwrap();
        let (root_ctx, store) = files_context(&harness, "").await;
        store
            .set(
                keys::PATH_DENY,
                format!(
                    "{}\n{}",
                    root.join("private").display(),
                    tree.join("private").display()
                ),
                false,
            )
            .await
            .unwrap();
        let tree_ctx = Arc::new(ToolContext {
            session_id: harness.ctx.session_id,
            root: tree.clone(),
            workspace_root: harness.ctx.root.clone(),
            sessions: Arc::clone(&harness.ctx.sessions),
            originals: None,
            settings: Some(Arc::clone(&store)),
        });
        // The workspace root, and a session in its own worktree, which has no
        // floor but still gets literal denies.
        for ctx in [&root_ctx, &tree_ctx] {
            let tool = Shell::new(Arc::clone(ctx), ShellAccess::ReadWrite);
            let output = tool
                .execute(json!({"command": "cat private/a.txt"}), approved(None))
                .await
                .unwrap();
            assert!(!stdout(&output).contains("from-private"), "{output}");
            assert_eq!(output["sandboxed"], true);
            let filter = ctx.filter().await.unwrap();
            assert!(!filter.allows_read("private/a.txt"));
            assert!(!filter.allows_write("private/a.txt"));
        }
        let tool = Shell::new(root_ctx, ShellAccess::ReadWrite);
        let open = tool
            .execute(json!({"command": "cat open.txt"}), approved(None))
            .await
            .unwrap();
        assert_eq!(stdout(&open), "from-open", "{open}");
    }

    #[tokio::test]
    async fn a_files_hide_glob_hides_and_a_literal_entry_still_works() {
        let harness = harness().await;
        std::fs::create_dir_all(harness.root.join("deep/er")).unwrap();
        std::fs::write(harness.root.join("deep/er/a.dump"), "from-dump").unwrap();
        std::fs::write(harness.root.join("seed.sql"), "from-seed").unwrap();
        let (ctx, _) =
            files_context(&harness, "[files]\nhide = [\"*.dump\", \"seed.sql\"]\n").await;
        let tool = Shell::new(ctx, ShellAccess::ReadWrite);
        for (path, body) in [("deep/er/a.dump", "from-dump"), ("seed.sql", "from-seed")] {
            let output = tool
                .execute(json!({"command": format!("cat {path}")}), approved(None))
                .await
                .unwrap();
            assert!(!stdout(&output).contains(body), "{path}: {output}");
        }
    }

    #[tokio::test]
    async fn a_paths_entry_joins_path_once_approved() {
        let harness = harness().await;
        let bin = harness.root.join("tools/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let tool_path = bin.join("robi-project-tool");
        std::fs::write(&tool_path, "#!/bin/sh\necho from-project-tool\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tool_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let (ctx, _) = files_context(&harness, "[paths]\nentries = [\"tools/bin\"]\n").await;
        let tool = Shell::new(ctx, ShellAccess::ReadWrite);
        let args = json!({"command": "robi-project-tool"});
        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::NeedsApproval
        );
        let reason = tool.approval_reason(&args).await.expect("a reason");
        assert!(reason.contains("PATH        tools/bin"), "{reason}");

        let unapproved = tool.execute(args.clone(), approved(None)).await.unwrap();
        assert!(
            !stdout(&unapproved).contains("from-project-tool"),
            "{unapproved}"
        );

        let opened = tool
            .execute(args.clone(), approved(Some(reason)))
            .await
            .unwrap();
        assert_eq!(stdout(&opened), "from-project-tool\n", "{opened}");
        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::AllowImmediately
        );
    }

    #[tokio::test]
    async fn a_container_or_microvm_session_gets_no_host_path_settings() {
        use crate::domain::chat_session::model::PathRules;
        use crate::domain::settings::keys;
        let harness = harness().await;
        std::fs::write(harness.root.join(".env.local"), "A=1\n").unwrap();
        let (ctx, store) = files_context(
            &harness,
            "[files]\nallow_read = [\".env.local\"]\n\
             [paths]\nallow_read = [\"/opt/projectread\"]\nentries = [\"/opt/projectbin\"]\n",
        )
        .await;
        for (key, value) in [
            (keys::PATH_ALLOW_READ, "/opt/globalread"),
            (keys::PATH_ALLOW_WRITE, "/opt/globalwrite"),
            (keys::PATH_ENTRIES, "/opt/globalbin"),
            (keys::PATH_DENY, "/opt/denied"),
        ] {
            store.set(key, value.to_owned(), false).await.unwrap();
        }
        // Approve the file's list, as the card would.
        let tool = Shell::new(Arc::clone(&ctx), ShellAccess::ReadWrite);
        let args = json!({"command": "true"});
        let reason = tool.approval_reason(&args).await.expect("a reason");
        tool.execute(args, approved(Some(reason))).await.unwrap();

        let rules = |host_paths| {
            let ctx = Arc::clone(&ctx);
            async move {
                let mut rules = PathRules::default();
                ctx.append_configured_allows(&mut rules, host_paths).await;
                rules
            }
        };
        let joined = |list: &[String]| list.join("\n");

        let host = rules(true).await;
        for name in [
            "globalread",
            "globalbin",
            "projectread",
            "projectbin",
            ".env",
        ] {
            assert!(joined(&host.allow_read).contains(name), "{name}: {host:?}");
        }
        assert!(
            joined(&host.allow_write).contains("globalwrite"),
            "{host:?}"
        );

        // Isolated: only `[files]` opens, and the denies still apply.
        let isolated = rules(false).await;
        let reads = joined(&isolated.allow_read);
        for name in ["globalread", "globalbin", "projectread", "projectbin"] {
            assert!(!reads.contains(name), "{name}: {isolated:?}");
        }
        assert!(reads.contains(".env"), "{isolated:?}");
        assert!(isolated.allow_write.is_empty(), "{isolated:?}");
        assert!(
            joined(&isolated.deny_read).contains("denied"),
            "{isolated:?}"
        );
        assert!(
            joined(&isolated.deny_write).contains("denied"),
            "{isolated:?}"
        );
    }

    #[tokio::test]
    async fn an_edited_allow_list_asks_again_and_a_stale_approval_opens_nothing() {
        let harness = harness().await;
        std::fs::write(harness.root.join(".env.local"), "A=1\n").unwrap();
        std::fs::write(harness.root.join(".env.test"), "B=from-env-test\n").unwrap();
        let (ctx, _) = files_context(&harness, "[files]\nallow_read = [\".env.local\"]\n").await;
        let tool = Shell::new(ctx, ShellAccess::ReadWrite);
        let args = json!({"command": "cat .env.test"});
        let first = tool.approval_reason(&args).await.unwrap();
        tool.execute(args.clone(), approved(Some(first.clone())))
            .await
            .unwrap();

        std::fs::write(
            harness.root.join(".robi/sandbox.toml"),
            "[files]\nallow_read = [\".env.local\", \".env.test\"]\n",
        )
        .unwrap();
        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::NeedsApproval
        );
        // The approval of the old list does not cover the new one.
        let stale = tool
            .execute(args.clone(), approved(Some(first)))
            .await
            .unwrap();
        assert!(
            !stale["stdout"]
                .as_str()
                .unwrap_or_default()
                .contains("from-env-test"),
            "{stale}"
        );
    }

    #[tokio::test]
    async fn a_workspace_mechanism_waits_for_approval_and_shares_the_card_with_files() {
        use crate::domain::settings::keys;
        let harness = harness().await;
        std::fs::write(harness.root.join(".env.local"), "TOKEN=from-env-local\n").unwrap();
        let (ctx, store) = files_context(
            &harness,
            "mechanism = \"os\"\n[files]\nallow_read = [\".env.local\"]\n",
        )
        .await;
        // The user chose the container; the workspace asks for `os`.
        store
            .set(keys::SANDBOX_MECHANISM, "container".to_owned(), false)
            .await
            .unwrap();
        let tool = Shell::new(Arc::clone(&ctx), ShellAccess::ReadWrite);
        let args = json!({"command": "cat .env.local"});

        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::NeedsApproval
        );
        let reason = tool.approval_reason(&args).await.expect("a reason");
        assert!(reason.contains("mechanism = \"os\""), "{reason}");
        assert!(reason.contains("\"container\""), "{reason}");
        assert!(reason.contains("read        .env.local"), "{reason}");
        assert_eq!(
            ctx.workspace_mechanism().await.effective(),
            Mechanism::Container
        );

        // One card, both approvals: the call runs under `os` and opens the file.
        let ran = tool
            .execute(args.clone(), approved(Some(reason)))
            .await
            .unwrap();
        assert_eq!(ran["exit_code"], 0, "{ran}");
        assert!(
            ran["stdout"]
                .as_str()
                .unwrap_or_default()
                .contains("from-env-local"),
            "{ran}"
        );
        assert_eq!(ctx.workspace_mechanism().await.effective(), Mechanism::Os);
        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::AllowImmediately
        );

        // The call stored `os` on the session row, so an edit to the workspace
        // file does not reopen the question: the session keeps the sandbox it
        // started in. The workspace's own view still asks, which is what a new
        // session would see.
        std::fs::write(
            harness.root.join(".robi/sandbox.toml"),
            "mechanism = \"microvm\"\n[files]\nallow_read = [\".env.local\"]\n",
        )
        .unwrap();
        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::AllowImmediately
        );
        assert!(ctx.workspace_mechanism().await.pending_reason().is_some());
        assert_eq!(
            ctx.workspace_mechanism().await.effective(),
            Mechanism::Container
        );
        assert_eq!(ctx.session_mechanism().await.effective(), Mechanism::Os);
    }

    #[test]
    fn plan_mode_writes_the_session_roots_plans_directory() {
        let main = std::path::Path::new("/w/app");
        let tree = std::path::Path::new("/w/app/.robi/worktrees/0193");
        assert_eq!(
            plan_directory(ShellAccess::PlanReadOnly, tree),
            Some(tree.join(".robi/plans")),
            "a worktree session writes its own plans, which is the path it is told"
        );
        assert_eq!(
            plan_directory(ShellAccess::PlanReadOnly, main),
            Some(main.join(".robi/plans"))
        );
        // The other two modes have no extra writable directory.
        assert_eq!(plan_directory(ShellAccess::ReadOnly, tree), None);
        assert_eq!(plan_directory(ShellAccess::ReadWrite, tree), None);
    }

    #[test]
    fn a_refusal_about_the_setting_names_a_new_session_once_a_value_is_stored() {
        let message = "sandbox could not be applied: ... set sandbox_mechanism to os".to_owned();
        assert_eq!(
            stored_refusal(message.clone(), false),
            message,
            "a session with nothing stored can still be moved by the setting"
        );
        let fixed = stored_refusal(message, true);
        assert!(fixed.contains("start a new session"), "{fixed}");
        // A refusal that names something else keeps its own remedy.
        let other = "the runtime is missing; run make microvm-runtime".to_owned();
        assert_eq!(stored_refusal(other.clone(), true), other);
    }

    #[tokio::test]
    async fn a_stored_mechanism_retires_the_workspace_question() {
        use crate::domain::settings::keys;
        let harness = harness().await;
        std::fs::write(harness.root.join(".env.local"), "TOKEN=from-env-local\n").unwrap();
        let (ctx, store) = files_context(
            &harness,
            "mechanism = \"os\"\n[files]\nallow_read = [\".env.local\"]\n",
        )
        .await;
        store
            .set(keys::SANDBOX_MECHANISM, "container".to_owned(), false)
            .await
            .unwrap();
        // The session already ran a command under `os`, so the declaration no
        // longer applies to it and its card is gone.
        ctx.store_session_mechanism(Mechanism::Os).await.unwrap();
        let tool = Shell::new(Arc::clone(&ctx), ShellAccess::ReadWrite);
        let args = json!({"command": "cat .env.local"});

        let reason = tool.approval_reason(&args).await.expect("the files reason");
        assert!(!reason.contains("mechanism"), "{reason}");
        assert_eq!(
            ctx.session_mechanism().await.effective(),
            Mechanism::Os,
            "the stored value wins over the declaration"
        );
        // An edit to the declaration changes nothing for this session.
        std::fs::write(
            harness.root.join(".robi/sandbox.toml"),
            "mechanism = \"microvm\"\n[files]\nallow_read = [\".env.local\"]\n",
        )
        .unwrap();
        assert_eq!(ctx.session_mechanism().await.effective(), Mechanism::Os);
        assert_eq!(ctx.session_mechanism().await.pending_reason(), None);
    }

    #[tokio::test]
    async fn an_unsandboxed_call_stores_no_mechanism() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::ReadWrite);
        let ran = tool
            .execute(
                json!({"command": "echo hi", "unsandboxed": true}),
                approved(None),
            )
            .await
            .unwrap();
        assert_eq!(ran["exit_code"], 0, "{ran}");
        assert_eq!(ran["sandboxed"], false);
        let chat = harness
            .ctx
            .sessions
            .get_chat_session(harness.ctx.session_id)
            .await
            .unwrap();
        assert_eq!(
            chat.sandbox.mechanism, None,
            "a host command runs no sandbox, so it decides nothing"
        );
    }

    #[tokio::test]
    async fn two_first_calls_agree_on_one_mechanism() {
        let harness = harness().await;
        let first = Arc::clone(&harness.ctx);
        let second = Arc::clone(&harness.ctx);
        let (one, two) = tokio::join!(
            first.store_session_mechanism(Mechanism::Container),
            second.store_session_mechanism(Mechanism::MicroVm),
        );
        let one = one.unwrap();
        let two = two.unwrap();
        assert_eq!(one, two, "both callers read what the row holds");
        let chat = harness
            .ctx
            .sessions
            .get_chat_session(harness.ctx.session_id)
            .await
            .unwrap();
        assert_eq!(chat.sandbox.mechanism, Some(one));
    }

    #[tokio::test]
    async fn an_unknown_workspace_mechanism_refuses_the_call() {
        let harness = harness().await;
        let (ctx, _) = files_context(&harness, "mechanism = \"firecracker\"\n").await;
        let tool = Shell::new(ctx, ShellAccess::ReadWrite);
        let err = tool
            .execute(json!({"command": "true"}), approved(None))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("firecracker"), "{err}");
    }

    #[tokio::test]
    async fn files_hide_masks_a_file_off_the_floor_without_approval() {
        let harness = harness().await;
        std::fs::write(harness.root.join("customers.sql"), "secret rows\n").unwrap();
        let (ctx, _) = files_context(&harness, "[files]\nhide = [\"customers.sql\"]\n").await;
        let tool = Shell::new(ctx, ShellAccess::ReadWrite);
        let args = json!({"command": "cat customers.sql"});
        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::AllowImmediately
        );
        let result = tool.execute(args, approved(None)).await.unwrap();
        assert!(
            !result["stdout"]
                .as_str()
                .unwrap_or_default()
                .contains("secret rows"),
            "{result}"
        );
    }

    #[tokio::test]
    async fn a_worktree_session_reads_its_own_env_files_and_hide_still_applies() {
        let harness = harness().await;
        let tree = harness.ctx.root.join(".robi/worktrees/0193ab12");
        std::fs::create_dir_all(tree.join(".robi")).unwrap();
        std::fs::write(tree.join(".env.local"), "TOKEN=from-tree\n").unwrap();
        std::fs::write(tree.join("customers.sql"), "secret rows\n").unwrap();
        std::fs::write(
            tree.join(".robi/sandbox.toml"),
            "[files]\nhide = [\"customers.sql\"]\n",
        )
        .unwrap();
        let (files, _) = files_context(&harness, "").await;
        let ctx = Arc::new(ToolContext {
            session_id: harness.ctx.session_id,
            root: tree.clone(),
            workspace_root: harness.ctx.root.clone(),
            sessions: Arc::clone(&harness.ctx.sessions),
            originals: None,
            settings: files.settings.clone(),
        });
        assert!(ctx.in_worktree());
        let tool = Shell::new(Arc::clone(&ctx), ShellAccess::ReadWrite);

        let env = tool
            .execute(json!({"command": "cat .env.local"}), approved(None))
            .await
            .unwrap();
        assert_eq!(env["stdout"], "TOKEN=from-tree\n", "{env}");
        assert_eq!(env["sandboxed"], true);

        let hidden = tool
            .execute(json!({"command": "cat customers.sql"}), approved(None))
            .await
            .unwrap();
        assert!(
            !hidden["stdout"]
                .as_str()
                .unwrap_or_default()
                .contains("secret rows"),
            "{hidden}"
        );

        // The read tools agree with the sandbox.
        let filter = ctx.filter().await.unwrap();
        assert!(filter.allows_read(".env.local"));
        assert!(!filter.allows_read("customers.sql"));
    }

    fn git(cwd: &std::path::Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(cwd)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A linked worktree of the harness's root, with one uncommitted change.
    fn linked_worktree(harness: &crate::agent::tools::test_harness::Harness) -> Arc<ToolContext> {
        let root = &harness.ctx.root;
        git(root, &["init", "-q"]);
        std::fs::write(root.join("note.txt"), "one\n").unwrap();
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "first"]);
        git(
            root,
            &["worktree", "add", "-q", ".robi/worktrees/t1", "-b", "t1"],
        );
        let tree = root.join(".robi/worktrees/t1");
        std::fs::write(tree.join("note.txt"), "one\ntwo\n").unwrap();
        Arc::new(ToolContext {
            session_id: harness.ctx.session_id,
            root: tree,
            workspace_root: root.clone(),
            sessions: Arc::clone(&harness.ctx.sessions),
            originals: None,
            settings: None,
        })
    }

    #[tokio::test]
    async fn git_reads_work_in_a_linked_worktree_and_git_stays_write_denied() {
        let harness = harness().await;
        let ctx = linked_worktree(&harness);
        let main_git = harness.ctx.root.join(".git");
        for access in [ShellAccess::ReadOnly, ShellAccess::ReadWrite] {
            let tool = Shell::new(Arc::clone(&ctx), access);
            let diff = tool
                .execute(
                    json!({"command": "git diff && git log --oneline"}),
                    approved(None),
                )
                .await
                .unwrap();
            assert_eq!(diff["exit_code"], 0, "{access:?}: {diff}");
            let stdout = diff["stdout"].as_str().unwrap();
            assert!(stdout.contains("+two"), "{access:?}: {diff}");
            assert!(stdout.contains("first"), "{access:?}: {diff}");

            for target in [main_git.join("planted"), ctx.root.join(".git")] {
                let write = tool
                    .execute(
                        json!({"command": format!("echo x >> '{}'", target.display())}),
                        approved(None),
                    )
                    .await
                    .unwrap();
                assert_ne!(write["exit_code"], 0, "{access:?}: {write}");
            }
            assert!(!main_git.join("planted").exists());
        }
    }

    #[tokio::test]
    async fn a_hand_written_git_pointer_opens_nothing() {
        let harness = harness().await;
        let ctx = linked_worktree(&harness);
        // Another directory that claims the registered tree's git directory.
        let fake = harness.ctx.root.join("fake");
        std::fs::create_dir_all(&fake).unwrap();
        std::fs::copy(ctx.root.join(".git"), fake.join(".git")).unwrap();
        assert!(crate::agent::sandbox::git_common_dir(&ctx.root).is_some());
        assert_eq!(crate::agent::sandbox::git_common_dir(&fake), None);
        // And one that names a directory that is not git's.
        std::fs::write(
            fake.join(".git"),
            format!("gitdir: {}\n", harness.ctx.root.display()),
        )
        .unwrap();
        assert_eq!(crate::agent::sandbox::git_common_dir(&fake), None);
    }

    #[tokio::test]
    async fn an_invalid_files_entry_refuses_the_sandboxed_call() {
        let harness = harness().await;
        let (ctx, _) =
            files_context(&harness, "[files]\nallow_read = [\"../outside/.env\"]\n").await;
        let tool = Shell::new(ctx, ShellAccess::ReadWrite);
        let args = json!({"command": "echo hi"});
        // Asking first would be a wasted turn: the call is refused either way.
        assert_eq!(
            tool.requires_approval(&args).await,
            ApprovalDecision::AllowImmediately
        );
        let error = tool.execute(args, approved(None)).await.unwrap_err();
        assert!(
            error.to_string().contains("outside the workspace"),
            "{error}"
        );
    }

    #[test]
    fn a_blocked_floor_file_points_at_the_files_table() {
        let root = std::path::Path::new("/work/app");
        let hint = blocked_hint(
            "cat: /work/app/apps/web/.env.local: Operation not permitted",
            root,
            false,
            &[],
        )
        .unwrap();
        assert!(hint.contains("apps/web/.env.local is hidden"), "{hint}");
        assert!(hint.contains("[files].allow_read"), "{hint}");

        let container =
            blocked_hint("cat: /workspace/.env: Permission denied", root, false, &[]).unwrap();
        assert!(container.contains(".env is hidden"), "{container}");

        let plain = blocked_hint(
            "touch: /etc/hosts: Operation not permitted",
            root,
            false,
            &[],
        )
        .unwrap();
        assert!(!plain.contains("[files]"), "{plain}");
    }

    #[test]
    fn a_path_a_hide_pattern_names_says_so() {
        let root = std::path::Path::new("/work/app");
        let patterns = vec![
            crate::domain::settings::hide::HidePattern::parse("*.secret")
                .unwrap()
                .unwrap(),
            crate::domain::settings::hide::HidePattern::parse("config/prod.yml")
                .unwrap()
                .unwrap(),
        ];
        for line in [
            "cat: /work/app/conf/db.secret: Operation not permitted",
            "cat: /workspace/config/prod.yml: Permission denied",
        ] {
            let hint = blocked_hint(line, root, false, &patterns).unwrap();
            assert!(hint.contains("path_deny"), "{hint}");
            assert!(!hint.contains("[files].allow_read"), "{hint}");
        }
        let plain = blocked_hint(
            "touch: /etc/hosts: Operation not permitted",
            root,
            false,
            &patterns,
        )
        .unwrap();
        assert!(!plain.contains("path_deny"), "{plain}");
    }

    #[tokio::test]
    async fn an_isolated_shell_refuses_path_grants() {
        let harness = harness().await;
        let tool = Shell::new(Arc::clone(&harness.ctx), ShellAccess::ReadWrite).isolated(true);
        assert!(!tool.description().contains("read_paths"));
        let err = tool
            .execute(
                json!({"command": "cat ../other/notes", "read_paths": ["../other"]}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(err, ToolError::InvalidArgs(ref msg) if msg.contains("isolated")),
            "{err:?}"
        );
    }

    #[test]
    fn an_isolated_hint_does_not_offer_read_paths() {
        let root = std::path::Path::new("/work/app");
        let hint = blocked_hint("cat: /etc/hosts: Permission denied", root, true, &[]).unwrap();
        assert!(!hint.contains("read_paths"), "{hint}");
        assert!(hint.contains("unsandboxed"), "{hint}");
    }

    #[test]
    fn the_plan_description_names_the_one_writable_directory() {
        let descriptions: Vec<&str> = [
            READ_ONLY_DESCRIPTION,
            PLAN_DESCRIPTION,
            READ_WRITE_DESCRIPTION,
        ]
        .into_iter()
        .collect();
        assert!(descriptions[1].contains(".robi/plans"));
        assert!(descriptions[1].contains("no write_paths"));
        assert!(!descriptions[0].contains(".robi/plans"));
    }
}
