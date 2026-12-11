use chrono::{DateTime, Utc};
use robi_core::error::TurnOutcome;
use robi_core::ids::{SessionId, WorkspaceId};

use crate::domain::settings::Mechanism;

/// Display-only summary of the latest turn. The transcript is the source of truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TurnDisplay {
    #[default]
    Idle,
    Pending,
    AwaitingApproval,
    Failed,
}

impl TurnDisplay {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Pending => "pending",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "idle" => Ok(Self::Idle),
            "pending" => Ok(Self::Pending),
            "awaiting_approval" => Ok(Self::AwaitingApproval),
            "failed" => Ok(Self::Failed),
            _ => Err(format!("unknown turn display: {value}")),
        }
    }

    /// Whether a stored display is known to match its transcript.
    ///
    /// `Pending` is the only value written while a turn is still running, so it is
    /// the only one a restart has to repair. `AwaitingApproval` is written when the
    /// actor stops at a pending call, and `reconciled_turn_display` reaches the same
    /// answer from the transcript, so it needs no repair either.
    pub fn is_settled(self) -> bool {
        !matches!(self, Self::Pending)
    }

    pub fn from_outcome(outcome: &TurnOutcome) -> Self {
        match outcome {
            TurnOutcome::Complete | TurnOutcome::Cancelled => Self::Idle,
            TurnOutcome::Paused => Self::AwaitingApproval,
            TurnOutcome::Failed(_) => Self::Failed,
        }
    }
}

/// Regex lists that decide which paths a session may read or write.
///
/// An empty allow list grants no exceptions. A write allow that beats a write
/// deny also permits the read. When several patterns match one
/// path, the match that ends furthest into the path wins. At the same end
/// byte, the pattern with more literal characters wins, and a deny wins a
/// remaining tie. Allowing a parent does not outrank a deny of a child name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathRules {
    pub allow_read: Vec<String>,
    pub allow_write: Vec<String>,
    pub deny_read: Vec<String>,
    pub deny_write: Vec<String>,
}

impl PathRules {
    /// Built-in patterns first, then the patterns stored on the session.
    ///
    /// The database holds only the session additions. Allow lists have no
    /// built-in patterns, so the stored allow list is the whole allow list.
    pub fn with_system_defaults(&self) -> Self {
        self.with_defaults(default_deny_patterns())
    }

    /// The built-in patterns for a session in its own worktree: the structural
    /// denies without the secret-file floor. Everything in the tree was put
    /// there on purpose, so nothing in it is hidden by name.
    pub fn with_worktree_defaults(&self) -> Self {
        self.with_defaults(structural_deny_patterns())
    }

    fn with_defaults(&self, defaults: Vec<String>) -> Self {
        Self {
            allow_read: self.allow_read.clone(),
            allow_write: self.allow_write.clone(),
            deny_read: append_patterns(defaults.clone(), &self.deny_read),
            deny_write: append_patterns(defaults, &self.deny_write),
        }
    }

    /// Compile every stored pattern. A bad regex is the caller's `BadRequest`.
    pub fn validate(&self) -> Result<(), String> {
        for pattern in self
            .allow_read
            .iter()
            .chain(&self.allow_write)
            .chain(&self.deny_read)
            .chain(&self.deny_write)
        {
            validate_pattern(pattern)?;
        }
        Ok(())
    }
}

/// Secret files, VCS internals, and anything outside the workspace.
pub fn default_deny_patterns() -> Vec<String> {
    append_patterns(structural_deny_patterns(), &floor_deny_patterns())
}

/// VCS internals and anything outside the workspace.
///
/// `^\.\.(/|$)` matches a relative path that starts with `..`. A grant of
/// `../gopi` reaches further, so that tree is allowed and a sibling is not.
pub fn structural_deny_patterns() -> Vec<String> {
    vec![r"^\.\.(/|$)".to_owned(), r"(^|/)\.git(/|$)".to_owned()]
}

/// The secret-file floor: names hidden wherever they appear in the workspace
/// root. A session in its own worktree does not get these.
pub fn floor_deny_patterns() -> Vec<String> {
    vec![
        r"(^|/)\.env$".to_owned(),
        r"(^|/)\.env\.[^/]+$".to_owned(),
        r"(^|/)[^/]+\.(pem|key)$".to_owned(),
        r"(^|/)id_rsa$".to_owned(),
        r"(^|/)id_ed25519$".to_owned(),
        r"(^|/)credentials\.json$".to_owned(),
        r"(^|/)secrets\.json$".to_owned(),
    ]
}

fn append_patterns(mut base: Vec<String>, extra: &[String]) -> Vec<String> {
    base.extend(extra.iter().cloned());
    base
}

/// A hostname for `allow_hosts`. No scheme, port, user info, or path.
///
/// A trailing dot is stripped. The stored form is lowercase.
pub fn normalize_host(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains("://") || raw.contains('@') || raw.contains('/') {
        return Err(format!("host must be a hostname: {raw}"));
    }
    let url = url::Url::parse(&format!("https://{raw}"))
        .map_err(|_| format!("host must be a hostname: {raw}"))?;
    if url.port().is_some() || url.path() != "/" || url.query().is_some() {
        return Err(format!("host must be a hostname: {raw}"));
    }
    let host = url
        .host_str()
        .ok_or_else(|| format!("host must be a hostname: {raw}"))?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        return Err(format!("host must be a hostname: {raw}"));
    }
    Ok(host)
}

pub fn validate_pattern(pattern: &str) -> Result<(), String> {
    regex::Regex::new(pattern)
        .map(|_| ())
        .map_err(|err| format!("invalid path pattern `{pattern}`: {err}"))
}

/// Which tool set and prompt prefix a session uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentMode {
    Ask,
    Plan,
    #[default]
    Agent,
}

impl AgentMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Plan => "plan",
            Self::Agent => "agent",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "ask" => Ok(Self::Ask),
            "plan" => Ok(Self::Plan),
            "agent" => Ok(Self::Agent),
            other => Err(format!("mode must be ask, plan, or agent: {other}")),
        }
    }
}

/// Model and effort for one mode.
///
/// An absent key inherits that mode's setting, then the fallback setting.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModeOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

impl ModeOverride {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.reasoning_effort.is_none()
    }
}

/// Per-mode model and effort overrides.
///
/// `{}` means every mode inherits. A stored object from before modes, with
/// top-level `model` and `reasoning_effort`, loads as the agent override.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ModelConfig {
    #[serde(default, skip_serializing_if = "ModeOverride::is_empty")]
    pub agent: ModeOverride,
    #[serde(default, skip_serializing_if = "ModeOverride::is_empty")]
    pub ask: ModeOverride,
    #[serde(default, skip_serializing_if = "ModeOverride::is_empty")]
    pub plan: ModeOverride,
}

impl ModelConfig {
    pub fn for_mode(&self, mode: AgentMode) -> &ModeOverride {
        match mode {
            AgentMode::Ask => &self.ask,
            AgentMode::Plan => &self.plan,
            AgentMode::Agent => &self.agent,
        }
    }

    pub fn for_mode_mut(&mut self, mode: AgentMode) -> &mut ModeOverride {
        match mode {
            AgentMode::Ask => &mut self.ask,
            AgentMode::Plan => &mut self.plan,
            AgentMode::Agent => &mut self.agent,
        }
    }
}

impl<'de> serde::Deserialize<'de> for ModelConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(serde::Deserialize)]
        struct Wire {
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            reasoning_effort: Option<String>,
            #[serde(default)]
            agent: ModeOverride,
            #[serde(default)]
            ask: ModeOverride,
            #[serde(default)]
            plan: ModeOverride,
        }

        let wire = Wire::deserialize(deserializer)?;
        let mut config = ModelConfig {
            agent: wire.agent,
            ask: wire.ask,
            plan: wire.plan,
        };
        if config.agent.is_empty() && (wire.model.is_some() || wire.reasoning_effort.is_some()) {
            config.agent = ModeOverride {
                model: wire.model,
                reasoning_effort: wire.reasoning_effort,
            };
        }
        Ok(config)
    }
}

/// Merge into one mode's override.
///
/// `None` leaves that key. `Some(None)` clears it. `Some(Some)` sets it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModeOverrideUpdate {
    pub model: Option<Option<String>>,
    pub reasoning_effort: Option<Option<String>>,
}

impl ModeOverrideUpdate {
    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.reasoning_effort.is_none()
    }

    pub fn apply(&self, target: &mut ModeOverride) {
        if let Some(model) = &self.model {
            target.model.clone_from(model);
        }
        if let Some(effort) = &self.reasoning_effort {
            target.reasoning_effort.clone_from(effort);
        }
    }
}

/// Merge into a stored [`ModelConfig`]. An absent mode is left as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelConfigUpdate {
    pub agent: Option<ModeOverrideUpdate>,
    pub ask: Option<ModeOverrideUpdate>,
    pub plan: Option<ModeOverrideUpdate>,
}

impl ModelConfigUpdate {
    pub fn is_empty(&self) -> bool {
        self.agent.as_ref().is_none_or(ModeOverrideUpdate::is_empty)
            && self.ask.as_ref().is_none_or(ModeOverrideUpdate::is_empty)
            && self.plan.as_ref().is_none_or(ModeOverrideUpdate::is_empty)
    }

    pub fn for_mode_mut(&mut self, mode: AgentMode) -> &mut Option<ModeOverrideUpdate> {
        match mode {
            AgentMode::Ask => &mut self.ask,
            AgentMode::Plan => &mut self.plan,
            AgentMode::Agent => &mut self.agent,
        }
    }
}

/// One MCP tool the session may call without asking again.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct McpAllow {
    pub server: String,
    pub tool: String,
}

/// One conversation in one workspace.
///
/// `title` stays unset until something writes one. The model does that after
/// the first turn, unless create or a rename already supplied one.
/// Where a session's work lives when the chat's worktree toggle is on.
///
/// `None` on [`ChatSession`] means the session works in the workspace root. The
/// four text fields are what the front ends show and what the harness passes to
/// `git`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// Absolute path of the worktree. Not the workspace root.
    pub path: String,
    /// The branch the worktree is on, for example `robi/0193ab12`.
    pub branch: String,
    /// The commit the branch started from, as a full SHA.
    pub base: String,
    /// What the table's `base` said, for display: `HEAD`, `origin/main`.
    pub base_ref: String,
    pub state: WorktreeState,
    /// Which setup step is running or failed. `None` otherwise.
    pub setup_phase: Option<SetupPhase>,
    /// What the user needs to read, by state: the failure for `setup_failed`,
    /// the reason for `root`, a skipped-step note for `ready`. `None` otherwise.
    pub message: Option<String>,
    /// When the current phase began. `None` when no phase is set.
    pub phase_started_at: Option<DateTime<Utc>>,
    /// The merge the user started and has not finished or aborted. Kept on the
    /// row so a merge that stopped for a conflict lands where the user asked,
    /// after a restart too. `None` when no merge is running.
    pub merge: Option<MergeRequest>,
    /// Where the branch name came from, which decides whether robi may rename
    /// or delete it.
    pub branch_source: BranchSource,
}

/// Where a worktree's branch name came from, as stored in
/// `worktree_branch_source`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BranchSource {
    /// Robi named it. Renamed once from the first title, while it has no
    /// upstream.
    #[default]
    Generated,
    /// The user typed it, at create or with a rename. Never renamed by robi.
    User,
    /// The branch existed before the session: a local branch, or a remote one
    /// robi made a tracking branch for. Never renamed or deleted by robi.
    Existing,
}

impl BranchSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Generated => "generated",
            Self::User => "user",
            Self::Existing => "existing",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "generated" => Ok(Self::Generated),
            "user" => Ok(Self::User),
            "existing" => Ok(Self::Existing),
            other => Err(format!("unknown worktree branch source `{other}`")),
        }
    }
}

/// How a merge lands the session branch on its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeStrategy {
    /// A `--no-ff` merge commit on the target.
    Merge,
    /// One commit on the target with the session's changes.
    Squash,
    /// The session's commits replayed on the target, then a fast-forward. The
    /// default: a linear history with the agent's commits kept.
    #[default]
    Rebase,
}

impl MergeStrategy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Squash => "squash",
            Self::Rebase => "rebase",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "merge" => Ok(Self::Merge),
            "squash" => Ok(Self::Squash),
            "rebase" => Ok(Self::Rebase),
            _ => Err(format!(
                "unknown merge strategy: {value}. Use merge, squash, or rebase"
            )),
        }
    }
}

/// What the user chose in the merge dialog, stored for the whole merge.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MergeRequest {
    /// The local branch the work lands on, for example `main` or
    /// `feature/ENG-123`.
    pub target: String,
    /// The commit a new target branch starts from. `None` when the target
    /// existed when the merge started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// What `from` was picked as, for the message: `main`, or the base ref.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_label: Option<String>,
    pub strategy: MergeStrategy,
    /// The commit message for `merge` and `squash`.
    pub message: String,
    /// Remove the tree once the merge lands.
    pub remove: bool,
    /// The target commit the tree integrated, set once that step is done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrated: Option<String>,
    /// What `[worktrees.merge] check` printed when it failed, until a fix
    /// passes or the user lands anyway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_failed: Option<String>,
    /// Set for **Sync with base**: the full ref the branch is rebased onto,
    /// such as `refs/remotes/origin/main`. A sync never lands anywhere and runs
    /// no check; `target` is its short name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_ref: Option<String>,
    /// Set when a sync changes the base: the old base commit. Only the commits
    /// after it are rebased (`git rebase --onto`), so a base branch that was
    /// squash-merged and deleted is not replayed onto the new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_from: Option<String>,
}

impl MergeRequest {
    /// Whether this is a sync with the base rather than a merge.
    pub fn is_sync(&self) -> bool {
        self.sync_ref.is_some()
    }
}

/// The message on a session that works in the workspace root, which is where a
/// session starts until its worktree toggle is turned on.
pub const WORKTREE_ROOT: &str = "This session works in the workspace root";

impl Worktree {
    /// A session that will never have a worktree, and the reason why.
    pub fn root(reason: impl Into<String>) -> Self {
        Self {
            path: String::new(),
            branch: String::new(),
            base: String::new(),
            base_ref: String::new(),
            state: WorktreeState::Root,
            setup_phase: None,
            message: Some(reason.into()),
            phase_started_at: None,
            merge: None,
            branch_source: BranchSource::Generated,
        }
    }
}

/// Lifecycle of one session's worktree, as stored in `worktree_state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorktreeState {
    /// Made, or being made. Setup has not been approved yet or is running.
    Preparing,
    /// The setup digest is not approved. The turn waits for the user.
    AwaitingSetup,
    /// Setup finished, or there was none. The turn may run.
    Ready,
    /// A setup command failed. The turn waits for retry or a decision.
    SetupFailed,
    /// A background job is taking the tree off disk and keeping the chat. It
    /// ends in `Removed`, or back where it was if the work could not be saved.
    Removing,
    /// The tree was removed from disk and the chat kept. The branch may still
    /// exist, with a snapshot of the uncommitted work beside it. The next send
    /// makes the tree again.
    Removed,
    /// The work landed on a target branch and the tree was removed. The next
    /// send makes a new tree, on a new branch, from that target.
    Merged,
    /// The session will never have one: not a git repository, a subdirectory of
    /// one, or submodules. The session works in the workspace root, as before.
    #[default]
    Root,
}

impl WorktreeState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::AwaitingSetup => "awaiting_setup",
            Self::Ready => "ready",
            Self::SetupFailed => "setup_failed",
            Self::Removing => "removing",
            Self::Removed => "removed",
            Self::Merged => "merged",
            Self::Root => "root",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "preparing" => Ok(Self::Preparing),
            "awaiting_setup" => Ok(Self::AwaitingSetup),
            "ready" => Ok(Self::Ready),
            "setup_failed" => Ok(Self::SetupFailed),
            "removing" => Ok(Self::Removing),
            "removed" => Ok(Self::Removed),
            "merged" => Ok(Self::Merged),
            "root" => Ok(Self::Root),
            _ => Err(format!("unknown worktree state: {value}")),
        }
    }

    /// Whether the session's turn may run in the worktree.
    pub fn is_ready(self) -> bool {
        matches!(self, Self::Ready)
    }

    /// Whether this state counts against `worktree_max_per_workspace`.
    ///
    /// A removed or merged worktree holds no disk, and a `root` session never
    /// had one.
    pub fn holds_a_worktree(self) -> bool {
        !matches!(self, Self::Removed | Self::Merged | Self::Root)
    }

    /// A tree that is off disk but that the next send makes again.
    pub fn is_parked(self) -> bool {
        matches!(self, Self::Removed | Self::Merged)
    }
}

/// Which step of the setup is running, or failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupPhase {
    /// `git worktree add` and the `include` copy.
    Create,
    /// `[worktrees.host] setup`, on the host.
    Host,
    /// `[worktrees.sandbox] setup`, in the session's sandbox.
    Sandbox,
}

impl SetupPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Host => "host",
            Self::Sandbox => "sandbox",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "create" => Ok(Self::Create),
            "host" => Ok(Self::Host),
            "sandbox" => Ok(Self::Sandbox),
            _ => Err(format!("unknown setup phase: {value}")),
        }
    }
}

/// Why a session runs the mechanism it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SandboxSource {
    /// Chosen by the global setting and the workspace file, not by the user.
    #[default]
    Default,
    /// Picked when the session was created. The workspace file was skipped.
    Override,
}

impl SandboxSource {
    pub fn as_str(self) -> &'static str {
        match self {
            SandboxSource::Default => "default",
            SandboxSource::Override => "override",
        }
    }

    /// Parses a stored value. An unknown or missing one reads as
    /// [`SandboxSource::Default`], which is what every row before the column
    /// existed means.
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("override") => SandboxSource::Override,
            _ => SandboxSource::Default,
        }
    }
}

/// The sandbox a session runs in.
///
/// The value is decided once. A Default session leaves `mechanism` empty until
/// its first sandboxed command, then stores what it ran under; an override
/// stores the user's choice when the session is created. Either way it does not
/// change afterwards, so editing the global setting or the workspace file never
/// moves a running session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionSandbox {
    /// `None` until a Default session runs its first sandboxed command.
    pub mechanism: Option<Mechanism>,
    pub source: SandboxSource,
}

impl SessionSandbox {
    /// What a session created with this choice stores.
    pub fn created(choice: Option<Mechanism>) -> Self {
        match choice {
            Some(mechanism) => SessionSandbox {
                mechanism: Some(mechanism),
                source: SandboxSource::Override,
            },
            None => SessionSandbox::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSession {
    pub id: SessionId,
    pub workspace_id: WorkspaceId,
    pub title: Option<String>,
    pub path_rules: PathRules,
    /// Hosts `web_fetch` may call without another approval card.
    ///
    /// Exact match after lowercasing and stripping a trailing dot.
    pub allow_hosts: Vec<String>,
    /// MCP tools this session may call without another approval.
    ///
    /// Each entry is one server id and the remote tool name. `[]` on create.
    pub mcp_allows: Vec<McpAllow>,
    pub mode: AgentMode,
    pub model_config: ModelConfig,
    /// Sidebar summary of the latest turn. Not read by the loop.
    pub turn_display: TurnDisplay,
    /// The session's worktree, or `None` when it works in the workspace root.
    pub worktree: Option<Worktree>,
    /// The sandbox this session runs in. Fixed after create; see
    /// [`SessionSandbox`].
    pub sandbox: SessionSandbox,
    /// Set once a delete is accepted. The row stays until the delete job has
    /// cleaned up what the session keeps outside it.
    pub deleting_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_used_at: DateTime<Utc>,
}

impl ChatSession {
    /// Refuse a change to a session that is being deleted.
    pub fn ensure_not_deleting(&self) -> Result<(), crate::domain::error::ServiceError> {
        match self.deleting_at {
            Some(_) => Err(crate::domain::error::ServiceError::Conflict(
                "this session is being deleted".into(),
            )),
            None => Ok(()),
        }
    }
}

/// Open a chat session. The adapter mints the id and the timestamps.
///
/// `title` is optional. Absent means the model still has to name the chat
/// session after the first turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateChatSessionCommand {
    pub workspace_id: WorkspaceId,
    pub title: Option<String>,
    pub mode: AgentMode,
    pub model_config: ModelConfig,
    /// `Some` picks the sandbox now and skips the global setting and the
    /// workspace file. `None` leaves it to the first sandboxed command.
    pub sandbox_mechanism: Option<Mechanism>,
}

/// Which half of a mode's override a write touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceKey {
    Model,
    Effort,
}

/// Change a chat session's title, path rules, or model config. The workspace stays put.
///
/// A `None` field is left as stored. `updated_at` moves only when a field is
/// present. `last_used_at` does not move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateChatSessionCommand {
    pub id: SessionId,
    pub title: Option<String>,
    pub allow_read: Option<Vec<String>>,
    pub allow_write: Option<Vec<String>>,
    pub deny_read: Option<Vec<String>>,
    pub deny_write: Option<Vec<String>>,
    pub allow_hosts: Option<Vec<String>>,
    pub mcp_allows: Option<Vec<McpAllow>>,
    pub mode: Option<AgentMode>,
    pub model_config: Option<ModelConfigUpdate>,
}

impl UpdateChatSessionCommand {
    /// Switch the session's mode. Every other field is left as stored.
    pub fn set_mode(id: SessionId, mode: AgentMode) -> Self {
        Self {
            mode: Some(mode),
            ..Self::empty(id)
        }
    }

    /// Set or clear one key of one mode's override.
    ///
    /// One key, not a whole [`ModeOverride`]: a model change must not clear the
    /// effort, because the two are written by two different controls. `None`
    /// clears the key — which is what `Use default` means — and the other key is
    /// absent, so the service leaves it alone.
    pub fn set_choice(
        id: SessionId,
        mode: AgentMode,
        key: ChoiceKey,
        value: Option<String>,
    ) -> Self {
        let mut update = ModeOverrideUpdate::default();
        match key {
            ChoiceKey::Model => update.model = Some(value),
            ChoiceKey::Effort => update.reasoning_effort = Some(value),
        }
        let mut config = ModelConfigUpdate::default();
        *config.for_mode_mut(mode) = Some(update);
        Self {
            model_config: Some(config),
            ..Self::empty(id)
        }
    }

    /// Every field absent, which is the base the constructors above vary from.
    fn empty(id: SessionId) -> Self {
        Self {
            id,
            title: None,
            allow_read: None,
            allow_write: None,
            deny_read: None,
            deny_write: None,
            allow_hosts: None,
            mcp_allows: None,
            mode: None,
            model_config: None,
        }
    }

    pub fn rename(id: SessionId, title: impl Into<String>) -> Self {
        Self {
            id,
            title: Some(title.into()),
            allow_read: None,
            allow_write: None,
            deny_read: None,
            deny_write: None,
            allow_hosts: None,
            mcp_allows: None,
            mode: None,
            model_config: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.allow_read.is_none()
            && self.allow_write.is_none()
            && self.deny_read.is_none()
            && self.deny_write.is_none()
            && self.allow_hosts.is_none()
            && self.mcp_allows.is_none()
            && self.mode.is_none()
            && self
                .model_config
                .as_ref()
                .is_none_or(ModelConfigUpdate::is_empty)
    }

    /// Validate the patterns this command would write.
    pub fn validate_patterns(&self) -> Result<(), String> {
        for patterns in [
            &self.allow_read,
            &self.allow_write,
            &self.deny_read,
            &self.deny_write,
        ]
        .into_iter()
        .flatten()
        {
            for pattern in patterns {
                validate_pattern(pattern)?;
            }
        }
        Ok(())
    }
}

/// Apply a patch onto `session`. Returns whether any field was present.
pub fn apply_session_update(session: &mut ChatSession, command: &UpdateChatSessionCommand) -> bool {
    if command.is_empty() {
        return false;
    }
    if let Some(title) = &command.title {
        session.title = Some(title.clone());
    }
    if let Some(patterns) = &command.allow_read {
        session.path_rules.allow_read.clone_from(patterns);
    }
    if let Some(patterns) = &command.allow_write {
        session.path_rules.allow_write.clone_from(patterns);
    }
    if let Some(patterns) = &command.deny_read {
        session.path_rules.deny_read.clone_from(patterns);
    }
    if let Some(patterns) = &command.deny_write {
        session.path_rules.deny_write.clone_from(patterns);
    }
    if let Some(hosts) = &command.allow_hosts {
        session.allow_hosts.clone_from(hosts);
    }
    if let Some(allows) = &command.mcp_allows {
        session.mcp_allows.clone_from(allows);
    }
    if let Some(mode) = command.mode {
        session.mode = mode;
    }
    if let Some(update) = &command.model_config {
        if let Some(agent) = &update.agent {
            agent.apply(&mut session.model_config.agent);
        }
        if let Some(ask) = &update.ask {
            ask.apply(&mut session.model_config.ask);
        }
        if let Some(plan) = &update.plan {
            plan.apply(&mut session.model_config.plan);
        }
    }
    true
}

#[cfg(test)]
mod write_tests {
    use super::*;

    #[test]
    fn set_mode_touches_only_the_mode() {
        let id = SessionId::new();
        let command = UpdateChatSessionCommand::set_mode(id, AgentMode::Plan);
        assert_eq!(command.mode, Some(AgentMode::Plan));
        assert!(command.model_config.is_none());
        assert!(command.title.is_none());
        assert!(!command.is_empty(), "a mode is a change");
    }

    #[test]
    fn set_choice_names_one_key_of_one_mode() {
        let id = SessionId::new();
        let command = UpdateChatSessionCommand::set_choice(
            id,
            AgentMode::Agent,
            ChoiceKey::Model,
            Some("ocg_glm-5.3".into()),
        );
        let config = command.model_config.as_ref().expect("a model config");
        let agent = config.agent.as_ref().expect("the agent mode");
        assert_eq!(agent.model, Some(Some("ocg_glm-5.3".to_owned())));
        assert_eq!(agent.reasoning_effort, None, "the effort is untouched");
        assert!(
            config.ask.is_none() && config.plan.is_none(),
            "one mode only"
        );

        // `Use default` is `Some(None)`: clear this key, leave its sibling.
        let cleared =
            UpdateChatSessionCommand::set_choice(id, AgentMode::Agent, ChoiceKey::Effort, None);
        let agent = cleared.model_config.unwrap().agent.unwrap();
        assert_eq!(agent.reasoning_effort, Some(None));
        assert_eq!(agent.model, None);
    }

    #[test]
    fn a_choice_write_merges_into_the_stored_override() {
        let mut stored = ModeOverride {
            model: Some("ant_claude".into()),
            reasoning_effort: Some("high".into()),
        };
        // Setting the model leaves the effort alone...
        ModeOverrideUpdate {
            model: Some(Some("ocg_glm-5.3".into())),
            reasoning_effort: None,
        }
        .apply(&mut stored);
        assert_eq!(stored.model.as_deref(), Some("ocg_glm-5.3"));
        assert_eq!(stored.reasoning_effort.as_deref(), Some("high"));

        // ...and clearing the effort leaves the model alone.
        ModeOverrideUpdate {
            model: None,
            reasoning_effort: Some(None),
        }
        .apply(&mut stored);
        assert_eq!(stored.model.as_deref(), Some("ocg_glm-5.3"));
        assert_eq!(stored.reasoning_effort, None);
    }
}
