//! Turn session path rules and one call's extra paths into sandbox roots.
//!
//! Stored rules stay four lists. This module emits only the shapes Seatbelt can
//! order: a literal prefix, an exact file, or the workspace wildcard. Any other
//! regex refuses the command.

use std::path::{Path, PathBuf};

use crate::domain::settings::hide::HidePattern;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkMode {
    Deny,
    Unrestricted,
}

/// Whether the confined process may write the workspace.
///
/// Ask and Plan run a [`WriteAccess::ReadOnly`] shell so that having a shell does
/// not mean having an editor. The `temp_dir` stays writable either way: it is
/// private to the call and discarded afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteAccess {
    ReadOnly,
    ReadWrite,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedRule {
    /// `^.*$`, the workspace itself. The profile already allows it.
    Workspace,
    Prefix {
        relative: String,
        directory: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessClass {
    Wide,
    ProtectedFile,
    ProtectedDir,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub sandboxed: bool,
    /// Whether the workspace and the write roots are writable.
    pub write: WriteAccess,
    pub workspace: PathBuf,
    /// Whether the secret-file floor (`.env`, `.env.*`, keys, and the rest)
    /// hides files inside `workspace`.
    ///
    /// False for a session in its own worktree: the tree holds tracked files
    /// and whatever `include`, an approved setup, or the agent put there, so
    /// nothing in it needs hiding. The floor still applies outside the
    /// workspace, and the credential trees, the deny lists, and the `.git`
    /// write deny do not change.
    pub workspace_floor: bool,
    pub home: PathBuf,
    pub temp_dir: PathBuf,
    pub cwd: PathBuf,
    pub network: NetworkMode,
    pub env: Vec<(String, String)>,
    pub toolchain_reads: Vec<PathBuf>,
    pub wide_reads: Vec<PathBuf>,
    pub wide_writes: Vec<PathBuf>,
    /// Read-write even when `write` is [`WriteAccess::ReadOnly`].
    ///
    /// S9: Plan mode's shell may write one directory, `.robi/plans`. These paths
    /// are emitted after the credential denies and before the floor, the `.git`
    /// deny, and the session deny lists, so every explicit deny still wins.
    pub extra_writes: Vec<PathBuf>,
    pub protected_read_files: Vec<PathBuf>,
    pub protected_write_files: Vec<PathBuf>,
    pub protected_read_dirs: Vec<PathBuf>,
    pub protected_write_dirs: Vec<PathBuf>,
    pub deny_reads: Vec<PathBuf>,
    pub deny_writes: Vec<PathBuf>,
    /// The user's additions to the floor: `path_deny` and the workspace's
    /// `[files].hide` patterns. Hidden like `.env`, with the same exemption for
    /// a session's own worktree, and opened the same way by an explicit grant.
    pub hide_patterns: Vec<HidePattern>,
}

impl Profile {
    /// [`classify_path`], with the profile's hide patterns on the floor too.
    pub fn classify(&self, path: &Path, home: &Path) -> AccessClass {
        match classify_path(path, home) {
            AccessClass::Wide if self.hidden_by_pattern(path) => {
                if path.is_dir() {
                    AccessClass::ProtectedDir
                } else {
                    AccessClass::ProtectedFile
                }
            }
            class => class,
        }
    }

    /// Whether a hide pattern matches `path` or one of its parents. An anchored
    /// pattern only matches inside the workspace.
    pub fn hidden_by_pattern(&self, path: &Path) -> bool {
        hidden_by(&self.hide_patterns, path, &self.workspace)
    }

    /// The profile an isolated sandbox (a container or a microVM) runs: no
    /// grant outside the workspace. Those sandboxes mount only the session's
    /// tree, its git directory, and Plan mode's directory, so a grant of a host
    /// path is dropped rather than mounted. A grant inside the tree mounts
    /// nothing new and stays: it is how `[files]` opens a secret file there.
    /// The deny lists stay.
    pub fn without_outside_grants(&self) -> Profile {
        let inside = |paths: &[PathBuf]| -> Vec<PathBuf> {
            paths
                .iter()
                .filter(|path| path.starts_with(&self.workspace))
                .cloned()
                .collect()
        };
        Profile {
            wide_reads: inside(&self.wide_reads),
            wide_writes: inside(&self.wide_writes),
            protected_read_files: inside(&self.protected_read_files),
            protected_write_files: inside(&self.protected_write_files),
            protected_read_dirs: inside(&self.protected_read_dirs),
            protected_write_dirs: inside(&self.protected_write_dirs),
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileError(pub String);

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn parse_rule(pattern: &str) -> Result<ParsedRule, ProfileError> {
    if pattern == r"^.*$" {
        return Ok(ParsedRule::Workspace);
    }
    let rest = pattern
        .strip_prefix('^')
        .ok_or_else(|| untranslatable(pattern))?;
    let (body, directory) = if let Some(body) = rest.strip_suffix(r"(/|$)") {
        (body, true)
    } else if let Some(body) = rest.strip_suffix('$') {
        (body, false)
    } else {
        return Err(untranslatable(pattern));
    };
    let relative = unescape_literal(pattern, body)?;
    if relative.is_empty() {
        return Err(untranslatable(pattern));
    }
    Ok(ParsedRule::Prefix {
        relative,
        directory,
    })
}

fn untranslatable(pattern: &str) -> ProfileError {
    ProfileError(format!(
        "path rule cannot be enforced by the sandbox: {pattern}"
    ))
}

fn unescape_literal(pattern: &str, body: &str) -> Result<String, ProfileError> {
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let Some(next) = chars.next() else {
                return Err(untranslatable(pattern));
            };
            out.push(next);
            continue;
        }
        if ".*+?()[]{}|^$".contains(ch) {
            return Err(untranslatable(pattern));
        }
        out.push(ch);
    }
    Ok(out)
}

pub fn classify_path(path: &Path, home: &Path) -> AccessClass {
    if credential_dir(path, home) {
        return AccessClass::ProtectedDir;
    }
    if floor_file_name(path) {
        return if path.is_dir() {
            AccessClass::ProtectedDir
        } else {
            AccessClass::ProtectedFile
        };
    }
    AccessClass::Wide
}

fn credential_dir(path: &Path, home: &Path) -> bool {
    credential_dirs(home).into_iter().any(|dir| path == dir)
}

/// The main checkout's git directory, for a workspace that is a linked worktree.
///
/// A worktree's `.git` is a file naming a directory under the main checkout's
/// `.git`, so git fails in the tree unless that one is readable too. `None` for
/// an ordinary checkout, or no checkout.
///
/// The pointer is data from the workspace, and following it opens a directory
/// outside it. It counts only when the directory it names is a git directory
/// that has this tree registered: a pointer written by hand at `~/Documents` or
/// another project's `.git` opens nothing.
pub fn git_common_dir(workspace: &Path) -> Option<PathBuf> {
    let dot_git = workspace.join(".git");
    if !dot_git.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&dot_git).ok()?;
    let pointer = text.lines().find_map(|line| line.strip_prefix("gitdir:"))?;
    let own = workspace.join(pointer.trim()).canonicalize().ok()?;
    let common = super::container::host::linked_git_dir(&dot_git)?;
    if own.parent()? != common.join("worktrees") {
        return None;
    }
    let registered = std::fs::read_to_string(own.join("gitdir")).ok()?;
    let registered = own.join(registered.trim()).canonicalize().ok()?;
    let is_git_dir = common.join("HEAD").is_file()
        && common.join("objects").is_dir()
        && common.join("refs").is_dir();
    (is_git_dir && registered == dot_git.canonicalize().ok()?).then_some(common)
}

/// Whether a write grant names `git` itself or something in it, rather than a
/// directory that happens to contain it.
pub fn grants_git_write(profile: &Profile, git: &Path) -> bool {
    profile
        .wide_writes
        .iter()
        .chain(&profile.protected_write_dirs)
        .chain(&profile.protected_write_files)
        .any(|path| path.starts_with(git))
}

/// The home directories that hold credentials, and Robi's own state.
///
/// Every mechanism keeps these closed unless the profile opens one by name.
/// Seatbelt denies them by subpath. A mount-based mechanism hides each one that
/// sits inside a mounted directory, so a grant of `~` does not open `~/.ssh`.
pub fn credential_dirs(home: &Path) -> Vec<PathBuf> {
    [
        ".ssh",
        ".aws",
        ".kube",
        ".gnupg",
        "Library/Keychains",
        ".robi",
    ]
    .into_iter()
    .map(|name| home.join(name))
    .collect()
}

/// Whether the file name is on the floor: `.env`, `.env.*`, keys, and the rest.
/// Name only, so it needs no `stat`.
pub fn floor_file_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    name == ".env"
        || name
            .strip_prefix(".env.")
            .is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name == "id_rsa"
        || name == "id_ed25519"
        || name == "credentials.json"
        || name == "secrets.json"
}

/// Whether one of `patterns` matches `path`, absolute or relative to
/// `workspace`. Compiles each pattern: for a handful of paths. A walk builds a
/// [`HideMatcher`] once instead.
pub fn hidden_by(patterns: &[HidePattern], path: &Path, workspace: &Path) -> bool {
    HideMatcher::new(patterns.iter()).matches(path, workspace)
}

/// Hide patterns compiled once, for checking many paths.
#[derive(Debug, Default)]
pub struct HideMatcher {
    /// `(anchored, regex over the relative or absolute path)`.
    rules: Vec<(bool, regex::Regex)>,
}

impl HideMatcher {
    pub fn new<'a>(patterns: impl Iterator<Item = &'a HidePattern>) -> Self {
        let rules = patterns
            .filter_map(|pattern| {
                // `relative_regex` is built from a validated pattern, so it compiles.
                regex::Regex::new(&pattern.relative_regex())
                    .ok()
                    .map(|regex| (pattern.anchored, regex))
            })
            .collect();
        Self { rules }
    }

    /// An anchored pattern matches only inside `workspace`; a name pattern
    /// matches anywhere.
    pub fn matches(&self, path: &Path, workspace: &Path) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let relative = if path.is_relative() {
            Some(path)
        } else {
            path.strip_prefix(workspace).ok()
        };
        let relative = relative.map(|path| path.display().to_string());
        let absolute = path.display().to_string();
        self.rules.iter().any(|(anchored, regex)| match anchored {
            true => relative
                .as_deref()
                .is_some_and(|relative| regex.is_match(relative)),
            false => regex.is_match(&absolute),
        })
    }
}

pub fn push_classified(path: PathBuf, home: &Path, read: bool, profile: &mut Profile) {
    match profile.classify(&path, home) {
        AccessClass::Wide if read => push_unique(&mut profile.wide_reads, path),
        AccessClass::Wide => push_unique(&mut profile.wide_writes, path),
        AccessClass::ProtectedFile if read => push_unique(&mut profile.protected_read_files, path),
        AccessClass::ProtectedFile => push_unique(&mut profile.protected_write_files, path),
        AccessClass::ProtectedDir if read => push_unique(&mut profile.protected_read_dirs, path),
        AccessClass::ProtectedDir => push_unique(&mut profile.protected_write_dirs, path),
    }
}

fn push_unique(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.iter().any(|existing| existing == &path) {
        paths.push(path);
    }
}

/// A session allow inside the workspace is already covered, except a floor file.
/// An allow outside the workspace becomes an extra read root.
pub fn apply_allow_read(
    pattern: &str,
    workspace: &Path,
    home: &Path,
    profile: &mut Profile,
) -> Result<(), ProfileError> {
    apply_allow(pattern, workspace, home, true, profile)
}

/// Same translation as [`apply_allow_read`], opening the path for write.
pub fn apply_allow_write(
    pattern: &str,
    workspace: &Path,
    home: &Path,
    profile: &mut Profile,
) -> Result<(), ProfileError> {
    apply_allow(pattern, workspace, home, false, profile)
}

fn apply_allow(
    pattern: &str,
    workspace: &Path,
    home: &Path,
    read: bool,
    profile: &mut Profile,
) -> Result<(), ProfileError> {
    match parse_rule(pattern)? {
        ParsedRule::Workspace => Ok(()),
        ParsedRule::Prefix {
            relative,
            directory,
        } => {
            let path = resolve_relative(workspace, &relative);
            if directory && path.is_file() {
                return Err(untranslatable(pattern));
            }
            if inside_workspace(&path, workspace) {
                if matches!(
                    profile.classify(&path, home),
                    AccessClass::ProtectedFile | AccessClass::ProtectedDir
                ) {
                    push_classified(path, home, read, profile);
                }
                return Ok(());
            }
            push_classified(path, home, read, profile);
            Ok(())
        }
    }
}

pub fn apply_deny(
    pattern: &str,
    workspace: &Path,
    read: bool,
    profile: &mut Profile,
) -> Result<(), ProfileError> {
    match parse_rule(pattern)? {
        ParsedRule::Workspace => Err(untranslatable(pattern)),
        ParsedRule::Prefix { relative, .. } => {
            let path = resolve_relative(workspace, &relative);
            if read {
                push_unique(&mut profile.deny_reads, path);
            } else {
                push_unique(&mut profile.deny_writes, path);
            }
            Ok(())
        }
    }
}

fn resolve_relative(workspace: &Path, relative: &str) -> PathBuf {
    let joined = workspace.join(relative);
    joined.canonicalize().unwrap_or(joined)
}

fn inside_workspace(path: &Path, workspace: &Path) -> bool {
    let workspace = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    path.starts_with(&workspace)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_profile(workspace: &Path) -> Profile {
        Profile {
            sandboxed: true,
            write: WriteAccess::ReadWrite,
            workspace: workspace.to_path_buf(),
            workspace_floor: false,
            home: PathBuf::from("/home/ada"),
            temp_dir: PathBuf::from("/tmp/robi-call"),
            cwd: workspace.to_path_buf(),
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

    #[test]
    fn grant_patterns_parse_and_a_wildcard_does_not() {
        assert_eq!(
            parse_rule(r"^src/\.env$").unwrap(),
            ParsedRule::Prefix {
                relative: "src/.env".to_owned(),
                directory: false
            }
        );
        assert_eq!(
            parse_rule(r"^\.\./gopi(/|$)").unwrap(),
            ParsedRule::Prefix {
                relative: "../gopi".to_owned(),
                directory: true
            }
        );
        assert_eq!(parse_rule(r"^.*$").unwrap(), ParsedRule::Workspace);
        assert!(parse_rule(r"^src/.*$").is_err());
        assert!(parse_rule(r"(^|/)\.env$").is_err());
    }

    #[test]
    fn an_env_file_is_protected_and_a_source_file_is_not() {
        let home = Path::new("/Users/ada");
        assert_eq!(
            classify_path(Path::new("/work/src/.env"), home),
            AccessClass::ProtectedFile
        );
        assert_eq!(
            classify_path(Path::new("/work/src/main.rs"), home),
            AccessClass::Wide
        );
        assert_eq!(
            classify_path(&home.join(".ssh"), home),
            AccessClass::ProtectedDir
        );
    }

    #[test]
    fn an_isolated_profile_keeps_only_grants_inside_the_workspace() {
        let workspace = PathBuf::from("/work/app/.robi/worktrees/0193ab12");
        let profile = Profile {
            wide_reads: vec![workspace.join("docs"), PathBuf::from("/work/other")],
            wide_writes: vec![PathBuf::from("/tmp/out")],
            protected_read_files: vec![
                workspace.join("cloud/.env"),
                PathBuf::from("/work/app/.env"),
            ],
            deny_reads: vec![PathBuf::from("/work/secret")],
            ..test_profile(&workspace)
        };
        let isolated = profile.without_outside_grants();
        assert_eq!(isolated.wide_reads, vec![workspace.join("docs")]);
        assert!(isolated.wide_writes.is_empty());
        assert_eq!(
            isolated.protected_read_files,
            vec![workspace.join("cloud/.env")]
        );
        assert_eq!(isolated.deny_reads, profile.deny_reads);
        assert_eq!(isolated.workspace, workspace);
    }
}
