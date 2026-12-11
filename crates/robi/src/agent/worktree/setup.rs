//! Running a worktree's setup and teardown, and the marker beside the tree.
//!
//! The host half runs as the user, outside every sandbox, the way an approved
//! `unsandboxed: true` shell call does: its own process group, a timeout, and the
//! parent's `PATH`. It exists for the steps that only work there, such as
//! `docker compose` or reading `~/.npmrc`.
//!
//! The environment is built from a fixed list, never copied: hidden variables
//! (`cargo`'s `CARGO_*` credentials, for one) are not inherited, and the only
//! secret-named values that cross are the names in `[worktrees] pass_env`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use robi_core::ids::SessionId;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::agent::sandbox::{run_command, CommandOutput, Request};
use crate::agent::worktree::paths;

/// The output cap for one setup run. Setup output is logged, not read.
const OUTPUT_LIMIT: usize = 256 * 1024;

/// What the harness records beside a worktree, so a startup sweep can decide
/// about teardown once the session row is gone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    /// Whether the host setup ran. A skipped setup made nothing to tear down.
    pub host_setup_ran: bool,
}

/// Write the marker beside the worktree. A file in the tree would show in
/// `git status` and in the agent's diff.
pub fn write_marker(worktree: &Path, marker: &Marker) -> Result<(), String> {
    let path = paths::marker_path(worktree);
    let text = serde_json::to_string_pretty(marker).map_err(|err| err.to_string())?;
    std::fs::write(&path, text).map_err(|err| format!("write {}: {err}", path.display()))
}

/// Read the marker. Absent or unreadable is the default, which claims nothing
/// ran and so runs no teardown.
pub fn read_marker(worktree: &Path) -> Marker {
    std::fs::read_to_string(paths::marker_path(worktree))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Everything the environment needs to name the trees and the session.
pub struct Environment<'a> {
    pub home: &'a Path,
    pub root: &'a Path,
    pub worktree: &'a Path,
    pub branch: &'a str,
    pub session: SessionId,
    /// Names only. Each value is read from the parent environment here.
    pub pass_env: &'a [String],
    /// Newline-separated directories appended to `PATH`. A line may start `~/`.
    pub path_entries: &'a str,
    /// The login shell's `PATH` (`sandbox::login_path`), read by the caller off
    /// the async runtime. Empty adds nothing.
    pub login_path: &'a str,
}

/// The variables a setup or teardown receives.
///
/// Built, never inherited, except `PATH`: the parent's, with the login shell's
/// missing entries and the configured ones appended
/// ([`crate::agent::sandbox::host_path`]), which is what an approved unsandboxed
/// command also gets.
pub fn environment(input: &Environment<'_>) -> Vec<(String, String)> {
    let parent_path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned());
    let path = crate::agent::sandbox::host_path(
        &parent_path,
        input.login_path,
        input.home,
        input.path_entries,
    );
    let mut env = vec![
        ("PATH".to_owned(), path),
        ("HOME".to_owned(), input.home.display().to_string()),
        (
            "LANG".to_owned(),
            std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".to_owned()),
        ),
        (
            "ROBI_ROOT_PATH".to_owned(),
            input.root.display().to_string(),
        ),
        (
            "ROBI_WORKTREE_PATH".to_owned(),
            input.worktree.display().to_string(),
        ),
        ("ROBI_BRANCH".to_owned(), input.branch.to_owned()),
        ("ROBI_SESSION_ID".to_owned(), input.session.to_string()),
        (
            "ROBI_SESSION_SHORT".to_owned(),
            paths::short_id(input.session),
        ),
    ];
    for name in input.pass_env {
        if let Ok(value) = std::env::var(name) {
            env.push((name.clone(), value));
        }
    }
    env
}

/// One finished setup run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// One line per command: the command, and what it exited with.
    pub lines: Vec<String>,
}

/// How many output lines a failure message keeps.
const TAIL_LINES: usize = 20;

/// The longest a failure message's output tail may be, in bytes.
const TAIL_BYTES: usize = 4 * 1024;

/// The setup log beside a worktree, appended to by every setup run.
///
/// The failure message carries only the end of the output. The log has all of
/// it, so a user can `tail -f` a slow setup or read why an earlier step warned.
#[derive(Debug, Clone)]
pub struct Log {
    path: PathBuf,
}

impl Log {
    pub fn for_worktree(worktree: &Path) -> Self {
        Self {
            path: paths::log_path(worktree),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A heading line, with the time, before a phase's commands.
    pub async fn section(&self, title: &str) {
        let stamp = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        self.append(format!("\n== {title} ({stamp}) ==\n")).await;
    }

    /// One plain line.
    pub async fn line(&self, text: &str) {
        self.append(format!("{text}\n")).await;
    }

    /// A command, everything it printed, and how it ended.
    pub async fn command(&self, command: &str, result: &Result<CommandOutput, String>) {
        let mut text = format!("$ {command}\n");
        match result {
            Ok(output) => {
                push_block(&mut text, &output.stdout);
                push_block(&mut text, &output.stderr);
                if output.truncated {
                    text.push_str("[output truncated]\n");
                }
                text.push_str(&format!("-> exit {}\n", output.exit_code));
            }
            Err(err) => text.push_str(&format!("-> could not run: {err}\n")),
        }
        self.append(text).await;
    }

    async fn append(&self, text: String) {
        let path = self.path.clone();
        let written = crate::agent::blocking::call(move || -> std::io::Result<()> {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            file.write_all(text.as_bytes())
        })
        .await;
        match written {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                tracing::warn!(path = %self.path.display(), %err, "setup log not written")
            }
            Err(err) => tracing::warn!(%err, "setup log not written"),
        }
    }
}

fn push_block(text: &mut String, block: &str) {
    if block.is_empty() {
        return;
    }
    text.push_str(block);
    if !block.ends_with('\n') {
        text.push('\n');
    }
}

/// Called before each command with its index, counting from 1, and its text.
pub type OnStep<'a> = dyn Fn(usize, &str) + Sync + 'a;

/// What a setup run reports as it goes, and where its output is kept.
pub struct Hooks<'a> {
    /// The table that sets the timeout, for the timeout sentence:
    /// `[worktrees.host]`.
    pub table: &'static str,
    pub log: Option<&'a Log>,
    /// Called before each command with its one-based index.
    pub on_step: Option<&'a OnStep<'a>>,
}

impl Hooks<'_> {
    /// No log and no progress, for the teardown.
    pub fn quiet(table: &'static str) -> Self {
        Self {
            table,
            log: None,
            on_step: None,
        }
    }
}

/// The sentence a failed setup command leaves on the session.
///
/// The command, how it ended, and the end of what it printed. Many tools write
/// their errors to stdout, so both streams count, stderr last.
pub fn failure_message(
    command: &str,
    result: &Result<CommandOutput, String>,
    timeout: Duration,
    table: &str,
) -> String {
    let output = match result {
        Ok(output) => output,
        Err(err) => return format!("`{command}` could not run: {err}"),
    };
    let head = if output.killed {
        format!(
            "`{command}` timed out after {} s (timeout_seconds in {table})",
            timeout.as_secs()
        )
    } else {
        format!("`{command}` exited with {}", output.exit_code)
    };
    let stderr = if output.killed {
        output
            .stderr
            .trim_end()
            .strip_suffix("command was killed")
            .unwrap_or(&output.stderr)
    } else {
        &output.stderr
    };
    let streams: Vec<&str> = [output.stdout.trim_end(), stderr.trim_end()]
        .into_iter()
        .filter(|stream| !stream.is_empty())
        .collect();
    let tail = tail(&streams.join("\n"));
    if tail.is_empty() {
        head
    } else {
        format!("{head}\n\n{tail}")
    }
}

/// The last [`TAIL_LINES`] non-empty-ended lines, cut to [`TAIL_BYTES`].
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let start = lines.len().saturating_sub(TAIL_LINES);
    let joined = lines[start..].join("\n");
    let joined = joined.trim_start_matches('\n');
    if joined.len() <= TAIL_BYTES {
        return joined.to_owned();
    }
    let mut cut = joined.len() - TAIL_BYTES;
    while !joined.is_char_boundary(cut) {
        cut += 1;
    }
    format!("\u{2026}{}", &joined[cut..])
}

/// Run `commands` in order, each with `/bin/sh -c`, in `worktree`.
///
/// Stops at the first non-zero exit. The error is [`failure_message`]: the
/// command, how it ended, and the end of its output.
pub async fn run(
    worktree: &Path,
    commands: &[String],
    env: Vec<(String, String)>,
    timeout: Duration,
    hooks: &Hooks<'_>,
) -> Result<Report, String> {
    let mut report = Report::default();
    for (index, command) in commands.iter().enumerate() {
        if let Some(on_step) = hooks.on_step {
            on_step(index + 1, command);
        }
        let result = run_command(Request {
            argv: vec!["/bin/sh".to_owned(), "-c".to_owned(), command.clone()],
            cwd: worktree.to_path_buf(),
            env: env.clone(),
            timeout,
            output_limit: OUTPUT_LIMIT,
            cancel: CancellationToken::new(),
            tap: Default::default(),
        })
        .await;
        if let Some(log) = hooks.log {
            log.command(command, &result).await;
        }
        match &result {
            Ok(output) if output.exit_code == 0 && !output.killed => {
                report
                    .lines
                    .push(format!("$ {command} -> {}", output.exit_code));
            }
            _ => return Err(failure_message(command, &result, timeout, hooks.table)),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("worktree-setup-tests")
            .join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[tokio::test]
    async fn commands_run_in_order_and_stop_at_a_failure() {
        let root = scratch("run");
        let env = vec![("PATH".to_owned(), "/usr/bin:/bin".to_owned())];
        let report = run(
            &root,
            &["touch one".to_owned(), "touch two".to_owned()],
            env.clone(),
            Duration::from_secs(30),
            &Hooks::quiet("[worktrees.host]"),
        )
        .await
        .unwrap();
        assert_eq!(report.lines.len(), 2);
        assert!(root.join("one").exists() && root.join("two").exists());

        let error = run(
            &root,
            &[
                "touch three".to_owned(),
                "exit 7".to_owned(),
                "touch four".to_owned(),
            ],
            env,
            Duration::from_secs(30),
            &Hooks::quiet("[worktrees.host]"),
        )
        .await
        .unwrap_err();
        assert!(error.starts_with("`exit 7` exited with 7"), "{error}");
        assert!(root.join("three").exists());
        assert!(!root.join("four").exists());
    }

    #[test]
    fn the_environment_names_the_trees_and_passes_only_named_variables() {
        let session = SessionId::new();
        std::env::set_var("ROBI_TEST_PASSED", "yes");
        std::env::set_var("ROBI_TEST_HIDDEN", "no");
        // `path_entries` directories that exist are appended; a missing one is not.
        let home = scratch("environment-home").canonicalize().unwrap();
        let tools = home.join("tools");
        std::fs::create_dir_all(home.join("bin")).unwrap();
        std::fs::create_dir_all(&tools).unwrap();
        let entries = format!("~/bin\n{}\n~/missing\n", tools.display());
        let env = environment(&Environment {
            home: &home,
            root: Path::new("/work/app"),
            worktree: Path::new("/work/app/.robi/worktrees/1a2b3c4d"),
            branch: "robi/1a2b3c4d",
            session,
            pass_env: &["ROBI_TEST_PASSED".to_owned()],
            path_entries: &entries,
            login_path: "/robi-test-login/bin",
        });
        let value = |key: &str| {
            env.iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        };
        assert_eq!(value("ROBI_ROOT_PATH").as_deref(), Some("/work/app"));
        assert_eq!(value("ROBI_BRANCH").as_deref(), Some("robi/1a2b3c4d"));
        assert_eq!(
            value("ROBI_SESSION_SHORT").as_deref(),
            Some(paths::short_id(session).as_str())
        );
        assert_eq!(value("ROBI_TEST_PASSED").as_deref(), Some("yes"));
        assert_eq!(value("ROBI_TEST_HIDDEN"), None);
        let path = value("PATH").unwrap();
        // The parent's `PATH` first, unchanged, then the login shell's missing
        // entries, then the configured ones.
        let parent = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned());
        assert!(path.starts_with(&parent), "{path}");
        assert!(
            path.ends_with(&format!(
                ":/robi-test-login/bin:{}:{}",
                home.join("bin").display(),
                tools.display()
            )),
            "{path}"
        );
    }

    #[test]
    fn the_marker_sits_beside_the_tree() {
        let root = scratch("marker");
        write_marker(
            &root,
            &Marker {
                host_setup_ran: true,
            },
        )
        .unwrap();
        assert_eq!(
            read_marker(&root),
            Marker {
                host_setup_ran: true
            }
        );
    }

    #[tokio::test]
    async fn a_failure_keeps_the_end_of_the_output_and_the_log_keeps_all_of_it() {
        let root = scratch("log");
        let log = Log::for_worktree(&root);
        let steps = std::sync::Mutex::new(Vec::new());
        let on_step = |index: usize, command: &str| {
            steps.lock().unwrap().push(format!("{index} {command}"));
        };
        let script = "for i in $(seq 1 30); do echo line $i; done; echo broke >&2; exit 3";
        let error = run(
            &root,
            &["echo first".to_owned(), script.to_owned()],
            vec![("PATH".to_owned(), "/usr/bin:/bin".to_owned())],
            Duration::from_secs(30),
            &Hooks {
                table: "[worktrees.sandbox]",
                log: Some(&log),
                on_step: Some(&on_step),
            },
        )
        .await
        .unwrap_err();
        assert!(
            error.starts_with(&format!("`{script}` exited with 3\n\n")),
            "{error}"
        );
        assert!(error.ends_with("line 30\nbroke"), "{error}");
        assert!(!error.contains("line 10\n"), "{error}");
        assert_eq!(steps.lock().unwrap().len(), 2);
        let text = std::fs::read_to_string(log.path()).unwrap();
        assert!(text.contains("$ echo first\nfirst\n-> exit 0"), "{text}");
        assert!(text.contains("line 1\n"), "{text}");
        assert!(text.contains("-> exit 3"), "{text}");
    }

    #[tokio::test]
    async fn a_timeout_names_the_table_that_sets_it() {
        let root = scratch("timeout");
        let error = run(
            &root,
            &["sleep 5".to_owned()],
            vec![("PATH".to_owned(), "/usr/bin:/bin".to_owned())],
            Duration::from_millis(200),
            &Hooks::quiet("[worktrees.host]"),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error,
            "`sleep 5` timed out after 0 s (timeout_seconds in [worktrees.host])"
        );
    }

    #[test]
    fn a_long_tail_is_cut_from_the_front() {
        let long = "x".repeat(TAIL_BYTES * 2);
        let cut = tail(&long);
        assert!(cut.starts_with('\u{2026}'));
        assert!(cut.len() <= TAIL_BYTES + 3);
    }
}
