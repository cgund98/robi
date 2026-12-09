//! Open a path inside a root in the user's editor, or reveal it.
//!
//! The peer of `POST /workspaces/{id}/open` and `/reveal`, shared with the
//! terminal's `/open`. [`program_for`] turns the resolved
//! [`Choice`](crate::domain::settings::editor::Choice) into a [`Program`],
//! [`target_inside`] confines the path, and [`argv`] builds the command line.
//!
//! **Nothing is spawned by [`argv`].** That is the half a test can run, so the
//! rules are asserted without starting a program. Nothing runs in a shell, and
//! every path argument is absolute, so none starts with `-`.

use std::path::{Path, PathBuf};

use super::editors::{self, ArgStyle, Detected};
use super::paths::absolute_inside;
use crate::domain::settings::editor::Choice;

/// Why a path, or the program that would open it, was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// The path is not inside the root.
    Path(super::paths::PathError),
    /// The stored template cannot be rendered, or is unset.
    Template(String),
    /// The chosen editor was not found on this machine.
    NotInstalled(&'static str),
    /// The program could not be started, or exited non-zero inside the window.
    Spawn(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Path(error) => write!(f, "{error}"),
            Self::NotInstalled(name) => write!(f, "{name} is not installed"),
            Self::Template(message) | Self::Spawn(message) => f.write_str(message),
        }
    }
}

impl From<super::paths::PathError> for OpenError {
    fn from(error: super::paths::PathError) -> Self {
        Self::Path(error)
    }
}

/// What runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Program {
    /// A detected editor's CLI.
    Editor { cli: PathBuf, style: ArgStyle },
    /// `open` on macOS, `xdg-open` elsewhere.
    System,
    /// A `file_open_command` template.
    Custom(String),
}

/// What is opened. Both paths are absolute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    File { path: PathBuf, line: Option<u32> },
    Folder(PathBuf),
}

impl Target {
    pub fn path(&self) -> &Path {
        match self {
            Self::File { path, .. } | Self::Folder(path) => path,
        }
    }
}

/// The program for `choice`, given what detection found.
pub fn program_for(choice: &Choice, detected: &[Detected]) -> Result<Program, OpenError> {
    match choice {
        Choice::System => Ok(Program::System),
        Choice::Custom(Some(template)) => Ok(Program::Custom(template.clone())),
        Choice::Custom(None) => Err(OpenError::Template(
            "file_open_command is not set; set it or choose another editor".into(),
        )),
        Choice::Known(known) => editors::find(detected, known.id)
            .map(|found| Program::Editor {
                cli: found.cli.clone(),
                style: found.style,
            })
            .ok_or(OpenError::NotInstalled(known.name)),
    }
}

/// Resolve `relative` inside `root`. Blank is the root itself, as a folder. A
/// directory is a folder and anything else a file. Blocking: it reads the disk.
pub fn target_inside(root: &Path, relative: &str, line: Option<u32>) -> Result<Target, OpenError> {
    if relative.trim().is_empty() {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        return Ok(Target::Folder(root));
    }
    let path = absolute_inside(root, relative)?;
    if path.is_dir() {
        Ok(Target::Folder(path))
    } else {
        Ok(Target::File { path, line })
    }
}

/// The argv for one open. `root` is the folder the editor opens the file in,
/// so its window is the project's, also in a worktree.
pub fn argv(program: &Program, root: &Path, target: &Target) -> Result<Vec<String>, OpenError> {
    let root = root.display().to_string();
    let argv = match (program, target) {
        (Program::Editor { cli, .. }, Target::Folder(folder)) => {
            vec![cli.display().to_string(), folder.display().to_string()]
        }
        (Program::Editor { cli, style }, Target::File { path, line }) => {
            let file = path.display().to_string();
            let file = match line {
                Some(line) => format!("{file}:{line}"),
                None => file,
            };
            let cli = cli.display().to_string();
            match (style, line) {
                (ArgStyle::Goto, Some(_)) => vec![cli, root, "--goto".into(), file],
                (ArgStyle::Goto, None) | (ArgStyle::Zed, _) => vec![cli, root, file],
            }
        }
        (Program::System, target) => vec![system_opener().into(), target_text(target)],
        (Program::Custom(template), target) => {
            let line = match target {
                Target::File { line, .. } => *line,
                Target::Folder(_) => None,
            };
            crate::domain::settings::open_command::render_open_command(
                template,
                &target_text(target),
                line,
            )
            .map_err(OpenError::Template)?
        }
    };
    Ok(argv)
}

/// The argv that shows `path` in the file manager: selected in Finder on
/// macOS, its folder opened elsewhere.
pub fn reveal_argv(path: &Path) -> Vec<String> {
    if cfg!(target_os = "macos") {
        vec!["open".into(), "-R".into(), path.display().to_string()]
    } else {
        let folder = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        vec!["xdg-open".into(), folder.display().to_string()]
    }
}

fn system_opener() -> &'static str {
    if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    }
}

fn target_text(target: &Target) -> String {
    target.path().display().to_string()
}

/// Build the argv and start it. Blocking: it waits for an early exit. Callers
/// run it off the async runtime, through `agent::blocking::call`.
pub fn open(program: &Program, root: &Path, target: &Target) -> Result<(), OpenError> {
    run(&argv(program, root, target)?)
}

/// Start `argv`, the same way [`open`] does.
pub fn run(argv: &[String]) -> Result<(), OpenError> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| OpenError::Spawn("nothing to run".into()))?;
    spawn_opener(program, args).map_err(OpenError::Spawn)
}

/// Start `program` and wait up to 10 seconds.
///
/// A process still running at the deadline is left running. A thread reaps it
/// later so it does not stay a zombie, and drains stderr so a full pipe cannot
/// stall the editor. A non-zero exit inside the window is an error.
fn spawn_opener(program: &str, args: &[String]) -> Result<(), String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| io_message(&err, program))?;
    let deadline = Duration::from_secs(crate::domain::settings::open_command::OPEN_TIMEOUT_SECONDS);
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    let _ = pipe.read_to_string(&mut stderr);
                }
                return Err(exit_message(program, status.code(), &stderr));
            }
            Ok(None) if started.elapsed() >= deadline => {
                std::thread::spawn(move || {
                    if let Some(mut pipe) = child.stderr.take() {
                        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
                    }
                    let _ = child.wait();
                });
                return Ok(());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(err) => return Err(io_message(&err, program)),
        }
    }
}

fn io_message(err: &std::io::Error, program: &str) -> String {
    let text = err.to_string();
    let text = text.split(" (os error").next().unwrap_or(&text);
    format!("{text}: {program}")
}

fn exit_message(program: &str, code: Option<i32>, stderr: &str) -> String {
    let code = code
        .map(|code| code.to_string())
        .unwrap_or_else(|| "signal".into());
    let stderr = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    let stderr: String = stderr.chars().take(400).collect();
    if stderr.is_empty() {
        format!("{program} exited {code}")
    } else {
        format!("{program} exited {code}: {stderr}")
    }
}

/// What a candidate path in a reply names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    File,
    Dir,
    Missing,
}

/// The kind of each of `paths`, resolved inside `root`.
///
/// `~`, a path that leaves the root, and the root itself are `Missing`: a
/// reply's link only ever opens something inside the session. Blocking.
pub fn path_kinds(root: &Path, paths: &[String]) -> Vec<PathKind> {
    paths
        .iter()
        .map(|path| {
            let path = path.trim();
            if path.is_empty() || path.starts_with('~') {
                return PathKind::Missing;
            }
            let Ok(absolute) = absolute_inside(root, path) else {
                return PathKind::Missing;
            };
            match std::fs::metadata(&absolute) {
                Ok(meta) if meta.is_dir() => PathKind::Dir,
                Ok(_) => PathKind::File,
                Err(_) => PathKind::Missing,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::settings::editor;

    fn workspace() -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!("robi-open-{unique}"));
        std::fs::create_dir_all(root.join("src")).expect("mkdir");
        std::fs::write(root.join("src").join("main.rs"), "fn main() {}\n").expect("write");
        root.canonicalize().expect("canonical root")
    }

    fn editor(style: ArgStyle) -> Program {
        Program::Editor {
            cli: PathBuf::from("/Applications/X.app/cli"),
            style,
        }
    }

    #[test]
    fn vs_code_opens_the_root_and_goes_to_the_line() {
        let root = workspace();
        let target = target_inside(&root, "src/main.rs", Some(12)).unwrap();
        let argv = argv(&editor(ArgStyle::Goto), &root, &target).unwrap();
        let file = root.join("src/main.rs").display().to_string();
        assert_eq!(
            argv,
            vec![
                "/Applications/X.app/cli".to_owned(),
                root.display().to_string(),
                "--goto".into(),
                format!("{file}:12"),
            ]
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn zed_takes_the_root_and_the_file_with_its_line() {
        let root = workspace();
        let target = target_inside(&root, "src/main.rs", Some(3)).unwrap();
        let argv = argv(&editor(ArgStyle::Zed), &root, &target).unwrap();
        assert_eq!(argv.len(), 3);
        assert_eq!(argv[1], root.display().to_string());
        assert!(argv[2].ends_with("src/main.rs:3"), "{argv:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn no_line_is_the_file_alone() {
        let root = workspace();
        let target = target_inside(&root, "src/main.rs", None).unwrap();
        let argv = argv(&editor(ArgStyle::Goto), &root, &target).unwrap();
        assert_eq!(argv.len(), 3, "{argv:?}");
        assert!(argv[2].ends_with("src/main.rs"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_blank_path_is_the_root_folder() {
        let root = workspace();
        let target = target_inside(&root, "  ", Some(4)).unwrap();
        assert_eq!(target, Target::Folder(root.clone()));
        let argv = argv(&editor(ArgStyle::Zed), &root, &target).unwrap();
        assert_eq!(argv[1], root.display().to_string());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_directory_is_a_folder() {
        let root = workspace();
        let target = target_inside(&root, "./src", None).unwrap();
        assert_eq!(target, Target::Folder(root.join("src")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_path_outside_the_root_is_refused() {
        let root = workspace();
        let error = target_inside(&root, "../secret", None).unwrap_err();
        assert!(matches!(error, OpenError::Path(_)), "{error:?}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_custom_template_still_renders() {
        let root = workspace();
        let target = target_inside(&root, "src/main.rs", Some(12)).unwrap();
        let program = Program::Custom("zed {file_path}:{line}".into());
        let argv = argv(&program, &root, &target).unwrap();
        assert_eq!(argv[0], "zed");
        assert!(argv[1].ends_with("src/main.rs:12"));
        let bad = Program::Custom("code {column}".into());
        assert!(matches!(
            super::argv(&bad, &root, &target),
            Err(OpenError::Template(_))
        ));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_editor_that_was_not_found_is_refused_by_name() {
        let choice = editor::resolve(Some("cursor"), None, &[]);
        assert_eq!(
            program_for(&choice, &[]).unwrap_err().to_string(),
            "Cursor is not installed"
        );
        let unset = editor::resolve(Some("custom"), None, &[]);
        assert!(matches!(
            program_for(&unset, &[]),
            Err(OpenError::Template(_))
        ));
    }

    #[test]
    fn path_kinds_stay_inside_the_root() {
        let root = workspace();
        let kinds = path_kinds(
            &root,
            &[
                "src/main.rs".into(),
                "./src".into(),
                "src/nope.rs".into(),
                "../etc".into(),
                "~/x".into(),
                "/etc/hosts".into(),
                root.join("src/main.rs").display().to_string(),
            ],
        );
        assert_eq!(
            kinds,
            vec![
                PathKind::File,
                PathKind::Dir,
                PathKind::Missing,
                PathKind::Missing,
                PathKind::Missing,
                PathKind::Missing,
                PathKind::File,
            ]
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
