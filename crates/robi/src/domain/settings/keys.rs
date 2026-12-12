//! Names the factory and the settings service share.
//!
//! The HTTP API only reads and writes these keys. Each one has a fixed secret
//! flag. A default, when there is one, is written through the store on the
//! first read so the files and later reads agree.

/// OpenCode Go bearer credential. Always a secret. No default.
pub const OPENCODE_GO_API_KEY: &str = "opencode_go_api_key";

/// Anthropic credential (`x-api-key`). Always a secret. No default.
pub const ANTHROPIC_API_KEY: &str = "anthropic_api_key";

/// DeepSeek bearer credential. Always a secret. No default.
pub const DEEPSEEK_API_KEY: &str = "deepseek_api_key";

/// Model id passed to the provider. Not a secret.
pub const MODEL: &str = "model";

/// `low`, `medium`, or `high`. Not a secret. Unset leaves the provider default.
pub const REASONING_EFFORT: &str = "reasoning_effort";

/// Optional model for ask mode. Empty inherits [`MODEL`].
pub const MODEL_ASK: &str = "model_ask";

/// Optional model for plan mode. Empty inherits [`MODEL`].
pub const MODEL_PLAN: &str = "model_plan";

/// Optional model for agent mode. Empty inherits [`MODEL`].
pub const MODEL_AGENT: &str = "model_agent";

/// Optional effort for ask mode. Empty inherits [`REASONING_EFFORT`].
pub const REASONING_EFFORT_ASK: &str = "reasoning_effort_ask";

/// Optional effort for plan mode. Empty inherits [`REASONING_EFFORT`].
pub const REASONING_EFFORT_PLAN: &str = "reasoning_effort_plan";

/// Optional effort for agent mode. Empty inherits [`REASONING_EFFORT`].
pub const REASONING_EFFORT_AGENT: &str = "reasoning_effort_agent";

/// Optional model for `delegate`'s review child. Empty inherits [`MODEL`].
///
/// Not a mode: a review is a subagent only, so this is not in [`model_key`].
pub const MODEL_REVIEW: &str = "model_review";

/// Optional effort for the review child. Empty inherits [`REASONING_EFFORT`].
pub const REASONING_EFFORT_REVIEW: &str = "reasoning_effort_review";

/// Settings key for one mode's model override.
pub fn model_key(mode: crate::domain::chat_session::model::AgentMode) -> &'static str {
    use crate::domain::chat_session::model::AgentMode;
    match mode {
        AgentMode::Ask => MODEL_ASK,
        AgentMode::Plan => MODEL_PLAN,
        AgentMode::Agent => MODEL_AGENT,
    }
}

/// Settings key for one mode's effort override.
pub fn effort_key(mode: crate::domain::chat_session::model::AgentMode) -> &'static str {
    use crate::domain::chat_session::model::AgentMode;
    match mode {
        AgentMode::Ask => REASONING_EFFORT_ASK,
        AgentMode::Plan => REASONING_EFFORT_PLAN,
        AgentMode::Agent => REASONING_EFFORT_AGENT,
    }
}

/// Optional provider base URL. Not a secret. Unset leaves the provider default.
/// Applies to OpenCode Go and Anthropic. DeepSeek uses [`DEEPSEEK_BASE_URL`].
pub const BASE_URL: &str = "base_url";

/// Optional DeepSeek base URL. Not a secret. Unset leaves `https://api.deepseek.com`.
pub const DEEPSEEK_BASE_URL: &str = "deepseek_base_url";

/// `on` or `off`. Not a secret. Absent and the stored default are `on`.
pub const PROVIDER_OPENCODE_GO: &str = "provider_opencode_go";

/// `on` or `off`. Not a secret. Absent and the stored default are `on`.
pub const PROVIDER_ANTHROPIC: &str = "provider_anthropic";

/// `on` or `off`. Not a secret. Absent and the stored default are `on`.
pub const PROVIDER_DEEPSEEK: &str = "provider_deepseek";

/// The provider is offered in the model list and can drive a turn.
pub const PROVIDER_ON: &str = "on";

/// The provider is left out of the model list, and a turn that needs it fails.
pub const PROVIDER_OFF: &str = "off";

/// True unless the stored value is [`PROVIDER_OFF`].
pub fn provider_enabled(value: Option<&str>) -> bool {
    value != Some(PROVIDER_OFF)
}

/// Extra system-prompt text. Not a secret. Unset adds no user block.
pub const SYSTEM_PROMPT: &str = "system_prompt";

/// Brave Search subscription token. Always a secret. No default.
pub const BRAVE_SEARCH_API_KEY: &str = "brave_search_api_key";

/// `on` or `off`. Not a secret. `on` makes every `web_search` wait for approval.
pub const WEB_SEARCH_APPROVAL: &str = "web_search_approval";

/// `on` or `off`. Not a secret. `on` makes the first `web_fetch` to a host wait.
pub const WEB_FETCH_APPROVAL: &str = "web_fetch_approval";

/// Newline-separated paths appended to the session read allow list.
/// A line may start with `~/`. Not a secret. Absent adds nothing.
pub const PATH_ALLOW_READ: &str = "path_allow_read";

/// Newline-separated paths appended to the session write allow list.
/// A line may start with `~/`. Not a secret. Absent adds nothing.
pub const PATH_ALLOW_WRITE: &str = "path_allow_write";

/// Newline-separated paths and patterns denied to every session, for read and
/// write. A line starting with `/` or `~/` is a literal path; any other line is
/// a hide pattern such as `*.secret` (see [`super::hide`]). Not a secret.
/// Absent adds nothing.
pub const PATH_DENY: &str = "path_deny";

/// Newline-separated directories appended to the sandbox `PATH`.
/// Each one is also a read allow. A line may start with `~/`. Not a secret.
pub const PATH_ENTRIES: &str = "path_entries";

/// The editor a clicked path opens in. An id from [`super::editor::KNOWN`],
/// `system`, or `custom`. Not a secret. Absent is Auto: the first editor found,
/// in the order of [`super::editor::KNOWN`]. See [`super::editor::resolve`].
pub const EDITOR: &str = "editor";

/// The argv template the `custom` [`EDITOR`] runs.
///
/// `{file_path}` is the absolute path and `{line}` is a 1-based line.
/// Not a secret. With [`EDITOR`] unset, a set template makes the editor `custom`.
pub const FILE_OPEN_COMMAND: &str = "file_open_command";

/// Model turns allowed in one primary-agent run. Not a secret.
pub const MAX_ITERATIONS: &str = "max_iterations";

/// Model turns allowed in one subagent run. Both child modes use it. Not a secret.
pub const SUBAGENT_MAX_ITERATIONS: &str = "subagent_max_iterations";

/// Written on the first read of [`MAX_ITERATIONS`].
pub const DEFAULT_MAX_ITERATIONS: &str = "50";

/// Written on the first read of [`SUBAGENT_MAX_ITERATIONS`].
pub const DEFAULT_SUBAGENT_MAX_ITERATIONS: &str = "50";

/// Inclusive upper bound for either iteration setting.
pub const MAX_ITERATIONS_LIMIT: u32 = 500;

/// Wall-clock seconds for one subagent. Not a secret.
pub const SUBAGENT_TIMEOUT_SECONDS: &str = "subagent_timeout_seconds";

/// Wall-clock seconds for one `shell` command. Not a secret.
pub const TOOL_TIMEOUT_SECONDS: &str = "tool_timeout_seconds";

/// `os` or `container`. Not a secret.
///
/// `os` is Seatbelt on macOS and bubblewrap on Linux, and it is the default.
/// `container` runs the command in a gVisor container over the Docker API, on
/// both platforms. Neither replaces the other.
pub const SANDBOX_MECHANISM: &str = "sandbox_mechanism";

/// Docker image for the container sandbox. Not a secret.
pub const SANDBOX_IMAGE: &str = "sandbox_image";

/// Registry image the microVM boots, `robi/agent-docker:1` by default. Not a
/// secret. A reference only: a local archive is named per workspace, in the
/// `[microvm]` table of `.robi/sandbox.toml`. Unset means the default.
pub const SANDBOX_MICROVM_IMAGE: &str = "sandbox_microvm_image";

/// The image the microVM boots when nothing names another: Docker Engine,
/// compose, and the agent toolchain.
pub const DEFAULT_SANDBOX_MICROVM_IMAGE: &str = "robi/agent-docker:1";

/// Whether an image string would be read by microsandbox as a host path.
///
/// microsandbox's `SandboxBuilder::image` binds such a string as the guest's
/// root filesystem, or boots it as a disk. Either is a host export outside the
/// share table. This mirrors `microsandbox_utils::looks_like_local_path_text`
/// (0.8.4), widened to `~` and every drive-letter form: none of these is a valid
/// registry reference, so wider is safe.
pub fn looks_like_host_path(image: &str) -> bool {
    let image = image.trim();
    image.is_empty()
        || image == "."
        || image == ".."
        || image.starts_with('/')
        || image.starts_with('\\')
        || image.starts_with('~')
        || image.starts_with("./")
        || image.starts_with("../")
        || image.starts_with(".\\")
        || image.starts_with("..\\")
        || matches!(image.as_bytes(), [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic())
}

/// Container runtime name, `runsc` by default. Not a secret.
pub const SANDBOX_RUNTIME: &str = "sandbox_runtime";

/// Container memory limit in MiB. Not a secret.
pub const SANDBOX_MEMORY_MB: &str = "sandbox_memory_mb";

/// Container CPU limit, in whole CPUs. Not a secret.
pub const SANDBOX_CPUS: &str = "sandbox_cpus";

/// Container process limit. Not a secret.
pub const SANDBOX_PIDS_LIMIT: &str = "sandbox_pids_limit";

/// `on` or `off`. Not a secret.
///
/// `on`, the default, keeps the container's network sandboxed: no interface
/// unless a call is approved for egress or the workspace declares a service.
/// `off` gives every sandboxed command full outbound networking.
///
/// Global only, and deliberately so: this is one decision about the machine, not
/// a per-project one. A workspace file cannot reach it.
pub const SANDBOX_NETWORK: &str = "sandbox_network";

/// The network is sandboxed. The default.
pub const NETWORK_ON: &str = "on";

/// The container is fully networked to the outside.
pub const NETWORK_OFF: &str = "off";

/// Written on the first read of [`SANDBOX_NETWORK`].
pub const DEFAULT_SANDBOX_NETWORK: &str = "on";

/// `on` or `off`. Not a secret. `on` lets a workspace's `.robi/sandbox.toml`
/// apply, under the settings screen's acknowledgement.
pub const SANDBOX_PROJECT_FILES: &str = "sandbox_project_files";

/// The stored value that lets a workspace file apply.
pub const PROJECT_FILES_ON: &str = "on";

/// The `[files]` allow lists the user approved, as space-separated SHA-256
/// digests of the workspace and its entries. Written by the shell tool when an
/// approved call runs, never through the HTTP API: it is not a known setting, so
/// the API refuses it, and a sandboxed command cannot approve its own list.
pub const SANDBOX_FILE_GRANTS: &str = "sandbox_file_grants";

/// The workspace `mechanism` declarations the user approved, as space-separated
/// SHA-256 digests of the workspace and the value. Written by the shell tool when
/// an approved call runs, never through the HTTP API, like
/// [`SANDBOX_FILE_GRANTS`].
pub const SANDBOX_MECHANISM_GRANTS: &str = "sandbox_mechanism_grants";

/// Written on the first read of [`SANDBOX_PROJECT_FILES`]. Off by default: a
/// cloned repository should not name the image it runs in.
pub const DEFAULT_SANDBOX_PROJECT_FILES: &str = "off";

/// Branch prefix for a session's worktree when the workspace table is silent.
/// May contain `/`. Not a secret. Read when a worktree is made.
pub const WORKTREE_BRANCH_PREFIX: &str = "worktree_branch_prefix";

/// Written on the first read of [`WORKTREE_BRANCH_PREFIX`].
pub const DEFAULT_WORKTREE_BRANCH_PREFIX: &str = "robi/";

/// A regular expression a branch name typed for a worktree must match in
/// full, so a name the remote's rules would refuse is caught at create. Empty
/// means no check. The workspace table's `branch_pattern` wins. Not a secret.
pub const WORKTREE_BRANCH_PATTERN: &str = "worktree_branch_pattern";

/// Live worktrees a workspace may hold at once. Whole number, 1 to
/// [`WORKTREE_MAX_LIMIT`]. Not a secret. Default 8.
pub const WORKTREE_MAX_PER_WORKSPACE: &str = "worktree_max_per_workspace";

/// Written on the first read of [`WORKTREE_MAX_PER_WORKSPACE`].
pub const DEFAULT_WORKTREE_MAX_PER_WORKSPACE: &str = "8";

/// Inclusive upper bound for [`WORKTREE_MAX_PER_WORKSPACE`].
pub const WORKTREE_MAX_LIMIT: u32 = 64;

/// `on` or `off`. `off` refuses every `[worktrees.host]` section on this
/// machine, and never runs its teardown. Not a secret. Default `on`.
pub const WORKTREE_HOST_SETUP: &str = "worktree_host_setup";

/// Written on the first read of [`WORKTREE_HOST_SETUP`].
pub const DEFAULT_WORKTREE_HOST_SETUP: &str = "on";

/// Days a worktree may sit idle before the idle job removes it, keeping the
/// chat and the branch. Whole number, 0 to [`WORKTREE_IDLE_DAYS_LIMIT`]; `0`
/// turns the job off. Not a secret. Default 14.
pub const WORKTREE_IDLE_DAYS: &str = "worktree_idle_days";

/// Written on the first read of [`WORKTREE_IDLE_DAYS`].
pub const DEFAULT_WORKTREE_IDLE_DAYS: &str = "14";

/// Inclusive upper bound for [`WORKTREE_IDLE_DAYS`].
pub const WORKTREE_IDLE_DAYS_LIMIT: u32 = 365;

/// The strategy the merge dialog starts on: `merge`, `squash`, or `rebase`.
/// Not a secret. Default `rebase`.
pub const WORKTREE_MERGE_STRATEGY: &str = "worktree_merge_strategy";

/// Written on the first read of [`WORKTREE_MERGE_STRATEGY`].
pub const DEFAULT_WORKTREE_MERGE_STRATEGY: &str = "rebase";

/// How the commit dialog commits: `stack` (a new commit each time, squashed on
/// demand) or `single` (the branch holds one commit, and a new commit folds
/// into it). `[worktrees] commit_style` overrides it per repository. Not a
/// secret. Default `stack`.
pub const WORKTREE_COMMIT_STYLE: &str = "worktree_commit_style";

/// Written on the first read of [`WORKTREE_COMMIT_STYLE`].
pub const DEFAULT_WORKTREE_COMMIT_STYLE: &str = "stack";

/// `on` or `off`. `on` adds a `Co-authored-by` trailer naming robi to the
/// commits the commit and squash dialogs make. Not a secret. Default `off`.
pub const COMMIT_COAUTHOR_TRAILER: &str = "commit_coauthor_trailer";

/// Written on the first read of [`COMMIT_COAUTHOR_TRAILER`].
pub const DEFAULT_COMMIT_COAUTHOR_TRAILER: &str = "off";

/// `on` or `off`. `on` opens new pull requests as drafts. Default `off`.
pub const CHANGE_REQUEST_DRAFT_DEFAULT: &str = "change_request_draft_default";

/// Written on the first read of [`CHANGE_REQUEST_DRAFT_DEFAULT`].
pub const DEFAULT_CHANGE_REQUEST_DRAFT_DEFAULT: &str = "off";

/// A URL with `{key}` where a ticket key goes, such as
/// `https://linear.app/acme/issue/{key}`. The pull request drafter links a
/// ticket key in the branch name with it. Empty: no link. Not a secret.
pub const CHANGE_REQUEST_TICKET_URL: &str = "change_request_ticket_url";

/// Seconds between pull request state polls. 0 turns the poll off; otherwise
/// 30 to 3600. Default 300. A change applies on the next tick.
pub const CHANGE_REQUEST_POLL_SECONDS: &str = "change_request_poll_seconds";

/// Written on the first read of [`CHANGE_REQUEST_POLL_SECONDS`].
pub const DEFAULT_CHANGE_REQUEST_POLL_SECONDS: &str = "300";

/// The bounds of a non-zero [`CHANGE_REQUEST_POLL_SECONDS`].
pub const CHANGE_REQUEST_POLL_RANGE: (u32, u32) = (30, 3600);

/// The poll interval a stored value means: `None` for off.
pub fn poll_interval(value: Option<&str>) -> Option<std::time::Duration> {
    let seconds = value
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(300);
    if seconds == 0 {
        return None;
    }
    let (low, high) = CHANGE_REQUEST_POLL_RANGE;
    Some(std::time::Duration::from_secs(u64::from(
        seconds.clamp(low, high),
    )))
}

/// Check a commit style: `single` or `stack`.
pub fn validate_commit_style(value: &str) -> Result<(), String> {
    match value {
        "single" | "stack" => Ok(()),
        _ => Err(format!(
            "worktree_commit_style must be single or stack, got {value}"
        )),
    }
}

/// The `[worktrees]` setup digests the user approved, space separated. Written
/// only when the user approves the card: it is not a known setting, so the HTTP
/// routes refuse it, and a configured command cannot approve its own setup.
pub const WORKTREE_SETUP_GRANTS: &str = "worktree_setup_grants";

/// Check a branch prefix without starting `git`.
///
/// `git check-ref-format --branch` is the real test, and the harness runs it
/// once a name is appended. This rejects the shapes that fail it in ways a
/// person cannot see: whitespace, `..`, `@{`, the characters git reserves, a
/// leading `-`, and an empty path component.
pub fn validate_worktree_prefix(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Ok(());
    }
    if value.starts_with('-') || value.starts_with('.') {
        return Err("worktree_branch_prefix must not start with `-` or `.`".into());
    }
    if value.contains("..") || value.contains("@{") {
        return Err("worktree_branch_prefix must not contain `..` or `@{`".into());
    }
    if value.contains("//") || value == "/" {
        return Err("worktree_branch_prefix must not contain `//`".into());
    }
    if value
        .chars()
        .any(|ch| ch.is_whitespace() || "~^:?*[\\".contains(ch) || ch.is_control())
    {
        return Err("worktree_branch_prefix must not contain whitespace or `~^:?*[\\`".into());
    }
    Ok(())
}

/// Check a branch pattern compiles. Empty is accepted and means no check.
pub fn validate_branch_pattern(value: &str) -> Result<(), String> {
    branch_pattern(value).map(|_| ())
}

/// Compile a branch pattern so it matches the whole name. `Ok(None)` for an
/// empty pattern.
pub fn branch_pattern(value: &str) -> Result<Option<regex::Regex>, String> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    regex::Regex::new(&format!("^(?:{value})$"))
        .map(Some)
        .map_err(|err| format!("worktree_branch_pattern is not a valid regular expression: {err}"))
}

/// The branch pattern a workspace table and the settings agree on. The table
/// wins, then the setting. Empty means no check.
pub fn worktree_branch_pattern(table: Option<&str>, setting: Option<&str>) -> String {
    match table {
        Some(pattern) => pattern.to_owned(),
        None => setting.unwrap_or_default().to_owned(),
    }
}

/// The branch prefix a workspace table and the settings agree on. The table
/// wins, then the setting, then [`DEFAULT_WORKTREE_BRANCH_PREFIX`].
pub fn worktree_prefix(table: Option<&str>, setting: Option<&str>) -> String {
    match table {
        Some(prefix) if !prefix.is_empty() => prefix.to_owned(),
        _ => match setting {
            Some(prefix) if !prefix.is_empty() => prefix.to_owned(),
            _ => DEFAULT_WORKTREE_BRANCH_PREFIX.to_owned(),
        },
    }
}

/// Written on the first read of [`SANDBOX_MECHANISM`].
pub const DEFAULT_SANDBOX_MECHANISM: &str = "os";

/// Written on the first read of [`SANDBOX_IMAGE`].
pub const DEFAULT_SANDBOX_IMAGE: &str = "cgundlach13/robi-agent:0.1.0";

/// Written on the first read of [`SANDBOX_RUNTIME`].
pub const DEFAULT_SANDBOX_RUNTIME: &str = "runc";

/// Written on the first read of [`SANDBOX_MEMORY_MB`].
pub const DEFAULT_SANDBOX_MEMORY_MB: &str = "4096";

/// Written on the first read of [`SANDBOX_CPUS`].
pub const DEFAULT_SANDBOX_CPUS: &str = "2";

/// Written on the first read of [`SANDBOX_PIDS_LIMIT`].
pub const DEFAULT_SANDBOX_PIDS_LIMIT: &str = "512";

/// The sandbox runs in a gVisor container. Set by `sandbox_mechanism`.
pub const MECHANISM_CONTAINER: &str = "container";

/// The sandbox runs in a libkrun microVM with its own Docker daemon. Set by
/// `sandbox_mechanism`.
pub const MECHANISM_MICROVM: &str = "microvm";

/// The sandbox runs under Seatbelt or bubblewrap. Set by `sandbox_mechanism`.
pub const MECHANISM_OS: &str = "os";

/// Inclusive upper bound for a container memory limit, in MiB. 64 GiB.
pub const SANDBOX_MEMORY_LIMIT_MB: u32 = 65_536;

/// Inclusive lower bound for a container memory limit, in MiB.
pub const SANDBOX_MEMORY_FLOOR_MB: u32 = 256;

/// Inclusive upper bound for a container process limit.
pub const SANDBOX_PIDS_MAX: u32 = 8_192;

/// Inclusive lower bound for a container process limit.
pub const SANDBOX_PIDS_FLOOR: u32 = 64;

/// Written on the first read of either timeout key. Two minutes.
pub const DEFAULT_TIMEOUT_SECONDS: &str = "120";

/// Inclusive upper bound for either timeout, in seconds. One hour.
pub const TIMEOUT_LIMIT_SECONDS: u32 = 3600;

/// Parse a stored iteration cap. An absent or unusable value is `default`.
pub fn parse_iterations(value: Option<&str>, default: u32) -> u32 {
    parse_bounded(value, default, MAX_ITERATIONS_LIMIT)
}

/// Parse a whole number from 1 through `max`. An absent or unusable value is `default`.
pub fn parse_bounded(value: Option<&str>, default: u32, max: u32) -> u32 {
    let Some(value) = value else {
        return default;
    };
    match value.parse::<u32>() {
        Ok(n) if (1..=max).contains(&n) => n,
        _ => default,
    }
}

/// The tool waits for an explicit approval.
pub const APPROVAL_ON: &str = "on";

/// The tool runs without an approval card.
pub const APPROVAL_OFF: &str = "off";

/// True unless the stored value is [`APPROVAL_OFF`].
pub fn approval_required(value: Option<&str>) -> bool {
    value != Some(APPROVAL_OFF)
}

/// Used when [`MODEL`] has not been stored yet.
pub const DEFAULT_MODEL: &str = "ocg_glm-5.3";

/// One key the API is allowed to read and write.
pub struct KnownSetting {
    pub secret: bool,
    /// Written to the store on the first read when the key is absent.
    pub default_value: Option<&'static str>,
}

/// The whitelist entry for `key`, or `None` when the API must refuse it.
pub fn known_setting(key: &str) -> Option<KnownSetting> {
    match key {
        OPENCODE_GO_API_KEY | ANTHROPIC_API_KEY | DEEPSEEK_API_KEY | BRAVE_SEARCH_API_KEY => {
            Some(KnownSetting {
                secret: true,
                default_value: None,
            })
        }
        MODEL => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_MODEL),
        }),
        PROVIDER_OPENCODE_GO | PROVIDER_ANTHROPIC | PROVIDER_DEEPSEEK => Some(KnownSetting {
            secret: false,
            default_value: Some(PROVIDER_ON),
        }),
        WEB_SEARCH_APPROVAL | WEB_FETCH_APPROVAL => Some(KnownSetting {
            secret: false,
            default_value: Some(APPROVAL_ON),
        }),
        REASONING_EFFORT
        | BASE_URL
        | DEEPSEEK_BASE_URL
        | SYSTEM_PROMPT
        | MODEL_ASK
        | MODEL_PLAN
        | MODEL_AGENT
        | MODEL_REVIEW
        | REASONING_EFFORT_ASK
        | REASONING_EFFORT_PLAN
        | REASONING_EFFORT_AGENT
        | REASONING_EFFORT_REVIEW
        | PATH_ALLOW_READ
        | PATH_ALLOW_WRITE
        | PATH_ENTRIES
        | PATH_DENY
        | EDITOR
        | FILE_OPEN_COMMAND => Some(KnownSetting {
            secret: false,
            default_value: None,
        }),
        MAX_ITERATIONS => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_MAX_ITERATIONS),
        }),
        SUBAGENT_MAX_ITERATIONS => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SUBAGENT_MAX_ITERATIONS),
        }),
        SUBAGENT_TIMEOUT_SECONDS | TOOL_TIMEOUT_SECONDS => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_TIMEOUT_SECONDS),
        }),
        SANDBOX_MECHANISM => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SANDBOX_MECHANISM),
        }),
        SANDBOX_IMAGE => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SANDBOX_IMAGE),
        }),
        SANDBOX_MICROVM_IMAGE => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SANDBOX_MICROVM_IMAGE),
        }),
        SANDBOX_RUNTIME => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SANDBOX_RUNTIME),
        }),
        SANDBOX_MEMORY_MB => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SANDBOX_MEMORY_MB),
        }),
        SANDBOX_CPUS => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SANDBOX_CPUS),
        }),
        SANDBOX_PIDS_LIMIT => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SANDBOX_PIDS_LIMIT),
        }),
        SANDBOX_PROJECT_FILES => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SANDBOX_PROJECT_FILES),
        }),
        SANDBOX_NETWORK => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_SANDBOX_NETWORK),
        }),
        WORKTREE_BRANCH_PREFIX => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_WORKTREE_BRANCH_PREFIX),
        }),
        WORKTREE_BRANCH_PATTERN => Some(KnownSetting {
            secret: false,
            default_value: None,
        }),
        WORKTREE_MAX_PER_WORKSPACE => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_WORKTREE_MAX_PER_WORKSPACE),
        }),
        WORKTREE_HOST_SETUP => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_WORKTREE_HOST_SETUP),
        }),
        WORKTREE_IDLE_DAYS => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_WORKTREE_IDLE_DAYS),
        }),
        WORKTREE_MERGE_STRATEGY => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_WORKTREE_MERGE_STRATEGY),
        }),
        WORKTREE_COMMIT_STYLE => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_WORKTREE_COMMIT_STYLE),
        }),
        COMMIT_COAUTHOR_TRAILER => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_COMMIT_COAUTHOR_TRAILER),
        }),
        CHANGE_REQUEST_DRAFT_DEFAULT => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_CHANGE_REQUEST_DRAFT_DEFAULT),
        }),
        CHANGE_REQUEST_TICKET_URL => Some(KnownSetting {
            secret: false,
            default_value: None,
        }),
        CHANGE_REQUEST_POLL_SECONDS => Some(KnownSetting {
            secret: false,
            default_value: Some(DEFAULT_CHANGE_REQUEST_POLL_SECONDS),
        }),
        _ => None,
    }
}
