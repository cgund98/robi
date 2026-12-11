//! The `[worktrees]` table of `.robi/sandbox.toml`.
//!
//! The table is optional. Without it a session that asks for a worktree still
//! gets one, built from [`defaults`]: `base = HEAD`, no include, no setup. The
//! table says what else to copy and run. What carries risk is the two setup
//! scripts and the `include` list, and those need their own approval, recorded
//! by [`Resolved::digest`].
//!
//! Which sessions ask is a front-end decision. The new-chat toggle starts off,
//! so a session works in the workspace root until someone turns it on.
//!
//! Every sub-table is `deny_unknown_fields`, so a typo in a field name is an
//! error rather than a step that silently never runs.
//!
//! Filesystem work: callers run [`load`] and [`Resolved::digest`] on the
//! blocking pool.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::domain::settings::keys;

/// The file the table lives in, relative to the workspace root.
pub const PROJECT_FILE: &str = ".robi/sandbox.toml";

/// Default timeout for one host `setup` or `teardown` run, in seconds.
pub const HOST_TIMEOUT_SECONDS: u64 = 300;

/// Shortest accepted host timeout.
pub const HOST_TIMEOUT_FLOOR: u64 = 10;

/// Default timeout for the sandbox `setup`, in seconds.
pub const SANDBOX_TIMEOUT_SECONDS: u64 = 600;

/// Shortest accepted sandbox timeout.
pub const SANDBOX_TIMEOUT_FLOOR: u64 = 30;

/// Longest accepted timeout, for either section.
pub const TIMEOUT_CEILING: u64 = 3600;

/// What `[worktrees]` may say. A typo is an error, not a silent no-op.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreesTable {
    /// Ignored or untracked files copied from the workspace root before any
    /// setup runs. Literal relative paths.
    #[serde(default)]
    pub include: Vec<String>,
    /// Overrides `worktree_branch_prefix` for this repository.
    pub branch_prefix: Option<String>,
    /// Overrides `worktree_branch_pattern` for this repository. An empty
    /// string turns the check off here even when the setting has one.
    pub branch_pattern: Option<String>,
    /// Overrides `worktree_commit_style` for this repository: `single` or
    /// `stack`.
    pub commit_style: Option<String>,
    /// The ref the branch starts from, resolved in the main checkout.
    pub base: Option<String>,
    /// Secret-named variables passed to both setups. Names only.
    #[serde(default)]
    pub pass_env: Vec<String>,
    pub host: Option<HostTable>,
    pub sandbox: Option<SandboxTable>,
    pub merge: Option<MergeTable>,
}

/// `[worktrees.merge]`: checks run in the session's sandbox before a merge
/// lands.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeTable {
    pub check: Option<Command>,
    pub network: Option<SandboxNetwork>,
    pub timeout_seconds: Option<u64>,
}

/// `[worktrees.host]`: runs on the user's machine, outside the sandbox.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostTable {
    pub setup: Option<Command>,
    pub teardown: Option<Command>,
    pub timeout_seconds: Option<u64>,
}

/// `[worktrees.sandbox]`: runs inside the session's sandbox.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxTable {
    pub setup: Option<Command>,
    pub network: Option<SandboxNetwork>,
    pub timeout_seconds: Option<u64>,
}

/// A setup or teardown: an array of commands, or one script path.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Command {
    /// Run each entry in order with `/bin/sh -c`. A failure stops the rest.
    Many(Vec<String>),
    /// A script path relative to the workspace root.
    Script(String),
}

impl Command {
    /// One shell command per entry. A script becomes `/bin/sh <path>`, which
    /// ignores the executable bit and does not depend on the sandbox `PATH`.
    pub fn commands(&self) -> Vec<String> {
        match self {
            Self::Many(commands) => commands.clone(),
            Self::Script(path) => vec![format!("/bin/sh {path}")],
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            Self::Many(commands) => commands.is_empty(),
            Self::Script(path) => path.trim().is_empty(),
        }
    }

    fn script(&self) -> Option<&str> {
        match self {
            Self::Many(_) => None,
            Self::Script(path) => Some(path.as_str()),
        }
    }
}

/// Whether the sandbox setup may reach the network. Unrestricted by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SandboxNetwork {
    Unrestricted,
    Deny,
}

impl SandboxNetwork {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unrestricted => "unrestricted",
            Self::Deny => "deny",
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum WorktreeConfigError {
    #[error("sandbox.toml did not parse: {0}")]
    Parse(String),
    #[error("sandbox.toml could not be read: {0}")]
    Read(String),
    #[error("[worktrees] entry `{0}` must be a path relative to the workspace root")]
    NotRelative(String),
    #[error("[worktrees] entry `{0}` is a pattern; list each path literally")]
    Pattern(String),
    #[error("[worktrees] entry `{0}` is under .git")]
    Git(String),
    #[error("[worktrees] entry `{0}` is outside the workspace")]
    Outside(String),
    #[error("[worktrees] `branch_prefix` {0}")]
    Prefix(String),
    #[error("[worktrees] `branch_pattern` {0}")]
    BranchPattern(String),
    #[error("[worktrees] `commit_style` must be single or stack, got `{0}`")]
    CommitStyle(String),
    #[error("[worktrees] `base` `{0}` must be a ref name, not an option")]
    Base(String),
    #[error("[worktrees] `pass_env` entry `{0}` is not a variable name")]
    EnvName(String),
    #[error("[worktrees.{section}] `timeout_seconds` must be {floor} to {TIMEOUT_CEILING}")]
    Timeout { section: &'static str, floor: u64 },
    #[error("[worktrees.{section}] a command is empty")]
    EmptyCommand { section: &'static str },
    #[error("[worktrees.{section}] script `{path}` could not be read: {error}")]
    Script {
        section: &'static str,
        path: String,
        error: String,
    },
}

/// The table after validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The canonical workspace root the table was read from.
    pub workspace: PathBuf,
    pub include: Vec<String>,
    pub branch_prefix: Option<String>,
    /// Not part of the digest: it decides which names a user may type, and
    /// changing it runs nothing.
    pub branch_pattern: Option<String>,
    /// Not part of the digest either: it changes how robi commits, and runs
    /// nothing.
    pub commit_style: Option<String>,
    /// `HEAD` when the table says nothing.
    pub base: String,
    pub pass_env: Vec<String>,
    pub host: Option<Host>,
    pub sandbox: Option<Sandbox>,
    /// `[worktrees.merge] check`, run in the sandbox before a merge lands.
    pub merge: Option<Sandbox>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub setup: Command,
    pub teardown: Option<Command>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    pub setup: Command,
    pub network: SandboxNetwork,
    pub timeout: Duration,
}

impl Resolved {
    /// Whether anything in the table needs the user's approval.
    ///
    /// `include` copies files; both setups run commands. An empty table needs
    /// nothing and makes a bare worktree.
    pub fn needs_approval(&self) -> bool {
        !self.include.is_empty()
            || self.host.is_some()
            || self.sandbox.is_some()
            || self.merge.is_some()
    }

    /// The digest the approval records.
    ///
    /// Covers the workspace root, `include`, `pass_env`, every `setup` and
    /// `teardown` value, and the contents of any script file one names. A
    /// changed script therefore means a new digest and a new approval.
    pub fn digest(&self) -> Result<String, WorktreeConfigError> {
        let mut hasher = Sha256::new();
        let mut field = |label: &str, value: &str| {
            hasher.update(label.as_bytes());
            hasher.update([0u8]);
            hasher.update(value.as_bytes());
            hasher.update([0u8]);
        };
        field("root", &self.workspace.display().to_string());
        for entry in &self.include {
            field("include", entry);
        }
        for name in &self.pass_env {
            field("pass_env", name);
        }
        if let Some(prefix) = &self.branch_prefix {
            field("branch_prefix", prefix);
        }
        field("base", &self.base);
        if let Some(host) = &self.host {
            field("host.setup", &host.setup.commands().join("\n"));
            if let Some(teardown) = &host.teardown {
                field("host.teardown", &teardown.commands().join("\n"));
            }
            for script in [
                host.setup.script(),
                host.teardown.as_ref().and_then(Command::script),
            ]
            .into_iter()
            .flatten()
            {
                field(
                    "host.script",
                    &self.read_script("host", script)?.unwrap_or_default(),
                );
            }
        }
        if let Some(sandbox) = &self.sandbox {
            field("sandbox.setup", &sandbox.setup.commands().join("\n"));
            field("sandbox.network", sandbox.network.as_str());
            if let Some(script) = sandbox.setup.script() {
                field(
                    "sandbox.script",
                    &self.read_script("sandbox", script)?.unwrap_or_default(),
                );
            }
        }
        if let Some(merge) = &self.merge {
            field("merge.check", &merge.setup.commands().join("\n"));
            field("merge.network", merge.network.as_str());
            if let Some(script) = merge.setup.script() {
                field(
                    "merge.script",
                    &self.read_script("merge", script)?.unwrap_or_default(),
                );
            }
        }
        Ok(hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect())
    }

    /// A script's contents, or `None` when the path is not a file.
    ///
    /// A missing script is not an error here: the setup itself will fail and say
    /// so, and refusing to compute a digest would hide the approval card.
    fn read_script(
        &self,
        section: &'static str,
        path: &str,
    ) -> Result<Option<String>, WorktreeConfigError> {
        let full = self.workspace.join(path);
        match std::fs::read_to_string(&full) {
            Ok(text) => Ok(Some(text)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(WorktreeConfigError::Script {
                section,
                path: path.to_owned(),
                error: err.to_string(),
            }),
        }
    }
}

/// The file as this module reads it: only `[worktrees]`.
///
/// No `deny_unknown_fields` here on purpose: the same file carries the sandbox
/// settings, and those belong to `container::config`.
#[derive(Debug, Default, Deserialize)]
struct ProjectFile {
    #[serde(default)]
    worktrees: Option<WorktreesTable>,
}

/// The table a workspace with no `[worktrees]` section uses: no include, no
/// setup, and `HEAD` as the base.
pub fn defaults(workspace: &Path) -> Resolved {
    resolve(workspace, WorktreesTable::default()).expect("an empty table has nothing to reject")
}

/// Read and validate `<workspace>/.robi/sandbox.toml`'s `[worktrees]`.
///
/// `Ok(None)` means the file is absent or has no table. Callers that need a
/// table to work from use [`defaults`] in that case.
pub fn load(workspace: &Path) -> Result<Option<Resolved>, WorktreeConfigError> {
    let path = workspace.join(PROJECT_FILE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(WorktreeConfigError::Read(err.to_string())),
    };
    let file: ProjectFile =
        toml::from_str(&text).map_err(|err| WorktreeConfigError::Parse(err.to_string()))?;
    let Some(table) = file.worktrees else {
        return Ok(None);
    };
    resolve(workspace, table).map(Some)
}

fn resolve(workspace: &Path, table: WorktreesTable) -> Result<Resolved, WorktreeConfigError> {
    let root = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());

    for entry in &table.include {
        validate_entry(entry)?;
    }
    for name in &table.pass_env {
        if !is_env_name(name) {
            return Err(WorktreeConfigError::EnvName(name.clone()));
        }
    }
    if let Some(prefix) = &table.branch_prefix {
        keys::validate_worktree_prefix(prefix).map_err(WorktreeConfigError::Prefix)?;
    }
    if let Some(pattern) = &table.branch_pattern {
        keys::validate_branch_pattern(pattern).map_err(|err| {
            WorktreeConfigError::BranchPattern(
                err.trim_start_matches("worktree_branch_pattern ")
                    .to_owned(),
            )
        })?;
    }
    if let Some(style) = &table.commit_style {
        keys::validate_commit_style(style)
            .map_err(|_| WorktreeConfigError::CommitStyle(style.clone()))?;
    }
    let base = table.base.unwrap_or_else(|| "HEAD".to_owned());
    if base.trim().is_empty() || base.starts_with('-') {
        return Err(WorktreeConfigError::Base(base));
    }

    let host = match table.host {
        Some(host) => {
            let setup = host.setup.unwrap_or(Command::Many(Vec::new()));
            if setup.is_empty() && host.teardown.is_none() {
                // A host table with no commands asks for nothing.
                None
            } else {
                if setup.is_empty() {
                    return Err(WorktreeConfigError::EmptyCommand { section: "host" });
                }
                if let Some(teardown) = &host.teardown {
                    if teardown.is_empty() {
                        return Err(WorktreeConfigError::EmptyCommand { section: "host" });
                    }
                }
                Some(Host {
                    setup,
                    teardown: host.teardown,
                    timeout: Duration::from_secs(timeout(
                        "host",
                        host.timeout_seconds,
                        HOST_TIMEOUT_SECONDS,
                        HOST_TIMEOUT_FLOOR,
                    )?),
                })
            }
        }
        None => None,
    };

    let sandbox = match table.sandbox {
        Some(sandbox) => match sandbox.setup {
            Some(setup) if !setup.is_empty() => Some(Sandbox {
                setup,
                network: sandbox.network.unwrap_or(SandboxNetwork::Unrestricted),
                timeout: Duration::from_secs(timeout(
                    "sandbox",
                    sandbox.timeout_seconds,
                    SANDBOX_TIMEOUT_SECONDS,
                    SANDBOX_TIMEOUT_FLOOR,
                )?),
            }),
            Some(_) => return Err(WorktreeConfigError::EmptyCommand { section: "sandbox" }),
            // A sandbox table with no setup runs nothing.
            None => None,
        },
        None => None,
    };

    let merge = match table.merge {
        Some(merge) => match merge.check {
            Some(check) if !check.is_empty() => Some(Sandbox {
                setup: check,
                network: merge.network.unwrap_or(SandboxNetwork::Unrestricted),
                timeout: Duration::from_secs(timeout(
                    "merge",
                    merge.timeout_seconds,
                    SANDBOX_TIMEOUT_SECONDS,
                    SANDBOX_TIMEOUT_FLOOR,
                )?),
            }),
            Some(_) => return Err(WorktreeConfigError::EmptyCommand { section: "merge" }),
            None => None,
        },
        None => None,
    };

    Ok(Resolved {
        workspace: root,
        include: table.include,
        branch_prefix: table.branch_prefix,
        branch_pattern: table.branch_pattern,
        commit_style: table.commit_style,
        base,
        pass_env: table.pass_env,
        host,
        sandbox,
        merge,
    })
}

fn timeout(
    section: &'static str,
    value: Option<u64>,
    default: u64,
    floor: u64,
) -> Result<u64, WorktreeConfigError> {
    match value {
        None => Ok(default),
        Some(value) if (floor..=TIMEOUT_CEILING).contains(&value) => Ok(value),
        Some(_) => Err(WorktreeConfigError::Timeout { section, floor }),
    }
}

/// A literal workspace-relative path: no pattern, no `..`, nothing under `.git`.
fn validate_entry(entry: &str) -> Result<(), WorktreeConfigError> {
    let trimmed = entry.trim();
    if trimmed.is_empty() || trimmed.contains(['*', '?', '[']) {
        return Err(WorktreeConfigError::Pattern(entry.to_owned()));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(WorktreeConfigError::Outside(entry.to_owned()));
    }
    for component in path.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(WorktreeConfigError::NotRelative(entry.to_owned()));
            }
        }
    }
    let normalised = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>();
    if normalised.first().is_some_and(|first| first == ".git")
        || normalised.iter().any(|part| part == ".git")
    {
        return Err(WorktreeConfigError::Git(entry.to_owned()));
    }
    Ok(())
}

fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, text: &str) {
        std::fs::create_dir_all(root.join(".robi")).unwrap();
        std::fs::write(root.join(PROJECT_FILE), text).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("worktree-config-tests")
            .join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn no_file_and_no_table_both_read_as_absent() {
        let root = scratch("absent");
        assert_eq!(load(&root).unwrap(), None);
        write(&root, "memory_mb = 8192\n");
        assert_eq!(load(&root).unwrap(), None);
    }

    #[test]
    fn the_defaults_are_a_bare_worktree_from_head() {
        let root = scratch("defaults");
        let table = defaults(&root);
        assert_eq!(table.base, "HEAD");
        assert!(!table.needs_approval());
        assert!(table.include.is_empty());
        assert!(table.host.is_none());
        assert!(table.sandbox.is_none());
    }

    #[test]
    fn an_empty_table_is_a_bare_worktree() {
        let root = scratch("empty");
        write(&root, "[worktrees]\n");
        let table = load(&root).unwrap().unwrap();
        assert_eq!(table.base, "HEAD");
        assert!(!table.needs_approval());
        assert!(table.host.is_none());
        assert!(table.sandbox.is_none());
    }

    #[test]
    fn every_field_parses() {
        let root = scratch("full");
        write(
            &root,
            r#"
[worktrees]
include = ["config/dev.toml"]
branch_prefix = "robi/"
base = "origin/main"
pass_env = ["NPM_TOKEN"]

[worktrees.host]
setup = ["echo host"]
teardown = ["echo bye"]
timeout_seconds = 120

[worktrees.sandbox]
setup = ["pnpm install"]
network = "deny"
timeout_seconds = 900
"#,
        );
        let table = load(&root).unwrap().unwrap();
        assert_eq!(table.include, vec!["config/dev.toml"]);
        assert_eq!(table.base, "origin/main");
        let host = table.host.as_ref().unwrap();
        assert_eq!(host.setup.commands(), vec!["echo host"]);
        assert_eq!(host.timeout, Duration::from_secs(120));
        let sandbox = table.sandbox.as_ref().unwrap();
        assert_eq!(sandbox.network, SandboxNetwork::Deny);
        assert_eq!(sandbox.timeout, Duration::from_secs(900));
        assert!(table.needs_approval());
    }

    #[test]
    fn a_script_path_becomes_one_shell_command() {
        let root = scratch("script");
        std::fs::write(root.join("setup.sh"), "echo hi\n").unwrap();
        write(&root, "[worktrees.sandbox]\nsetup = \"setup.sh\"\n");
        let table = load(&root).unwrap().unwrap();
        assert_eq!(
            table.sandbox.as_ref().unwrap().setup.commands(),
            vec!["/bin/sh setup.sh"]
        );
    }

    #[test]
    fn a_typo_in_a_field_name_is_an_error() {
        let root = scratch("typo");
        write(&root, "[worktrees]\ninclud = [\"a\"]\n");
        assert!(matches!(load(&root), Err(WorktreeConfigError::Parse(_))));
    }

    #[test]
    fn entries_must_be_literal_workspace_paths() {
        for entry in ["*.env", "../out", "/etc/passwd", ".git/config"] {
            let root = scratch(&format!("entry-{}", entry.replace(['/', '*', '.'], "_")));
            write(&root, &format!("[worktrees]\ninclude = [\"{entry}\"]\n"));
            assert!(load(&root).is_err(), "{entry} should be refused");
        }
    }

    #[test]
    fn a_bad_prefix_base_env_name_or_timeout_is_refused() {
        let cases = [
            "[worktrees]\nbranch_prefix = \"-x\"\n",
            "[worktrees]\nbranch_prefix = \"a//b\"\n",
            "[worktrees]\nbase = \"--upload-pack=x\"\n",
            "[worktrees]\npass_env = [\"1BAD\"]\n",
            "[worktrees.host]\nsetup = [\"x\"]\ntimeout_seconds = 2\n",
            "[worktrees.sandbox]\nsetup = [\"x\"]\ntimeout_seconds = 4000\n",
        ];
        for (index, text) in cases.iter().enumerate() {
            let root = scratch(&format!("bad-{index}"));
            write(&root, text);
            assert!(load(&root).is_err(), "case {index} should be refused");
        }
    }

    #[test]
    fn the_digest_changes_with_the_setup_and_with_its_script() {
        let root = scratch("digest");
        std::fs::write(root.join("setup.sh"), "echo one\n").unwrap();
        write(
            &root,
            "[worktrees]\ninclude = [\"a\"]\n[worktrees.host]\nsetup = \"setup.sh\"\n",
        );
        let first = load(&root).unwrap().unwrap().digest().unwrap();

        std::fs::write(root.join("setup.sh"), "echo two\n").unwrap();
        let second = load(&root).unwrap().unwrap().digest().unwrap();
        assert_ne!(first, second);

        write(
            &root,
            "[worktrees]\ninclude = [\"b\"]\n[worktrees.host]\nsetup = \"setup.sh\"\n",
        );
        let third = load(&root).unwrap().unwrap().digest().unwrap();
        assert_ne!(second, third);
    }
}
