//! The `[files]` table of `.robi/sandbox.toml`.
//!
//! A project names the floor files its sandboxed commands may see
//! (`allow_read`, `allow_write`) and extra files they may not (`hide`). The table
//! applies under every mechanism: the entries become path rules, and Seatbelt,
//! bubblewrap, the container, and the read tools' `PathFilter` all build from
//! those.
//!
//! The file is written by whoever wrote the repository, so the two allow lists
//! need the user's approval on top of `sandbox_project_files`. [`Resolved::digest`]
//! is what the approval records.
//!
//! Filesystem work: callers run [`load`] on the blocking pool.

use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

use super::container::config::PROJECT_FILE;

/// What `[files]` may say. A typo is an error, not a silent no-op.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilesTable {
    #[serde(default)]
    pub allow_read: Vec<String>,
    #[serde(default)]
    pub allow_write: Vec<String>,
    #[serde(default)]
    pub hide: Vec<String>,
}

/// The file as this module reads it: only `[files]`. The container settings own
/// the other fields and check them in `container::config`.
#[derive(Debug, Default, Deserialize)]
struct ProjectFile {
    #[serde(default)]
    files: FilesTable,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum FilesError {
    #[error("sandbox.toml did not parse: {0}")]
    Parse(String),
    #[error("[files] entry `{0}` is a pattern; list each path literally")]
    Pattern(String),
    #[error("[files] entry `{0}` must be a path relative to the workspace root")]
    NotRelative(String),
    #[error("[files] entry `{0}` is outside the workspace")]
    Outside(String),
    #[error("[files] cannot open `{0}` for write: it is under .git")]
    GitWrite(String),
}

/// One validated entry, as a path relative to the canonical workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What the file says, normalised: no leading `./`, no trailing `/`.
    pub declared: String,
    /// The canonical path relative to the workspace, with `/` separators.
    pub relative: String,
    pub directory: bool,
}

impl Entry {
    /// The path rule this entry becomes, in the form `parse_rule` accepts.
    pub fn pattern(&self) -> String {
        let escaped = regex::escape(&self.relative);
        if self.directory {
            format!(r"^{escaped}(/|$)")
        } else {
            format!(r"^{escaped}$")
        }
    }
}

/// The table after validation. An entry whose path does not exist is dropped
/// here: there is nothing to open or to hide.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub allow_read: Vec<Entry>,
    pub allow_write: Vec<Entry>,
    pub hide: Vec<Entry>,
    /// The allow lists as declared, before existence is checked. The digest and
    /// the approval card are built from these, so creating a listed file later
    /// does not ask again.
    declared_read: Vec<String>,
    declared_write: Vec<String>,
}

impl Resolved {
    /// Whether the table widens the sandbox at all.
    pub fn opens_files(&self) -> bool {
        !self.declared_read.is_empty() || !self.declared_write.is_empty()
    }

    /// SHA-256 of the canonical workspace and the sorted allow entries.
    ///
    /// An edit that adds, removes, or changes the mode of an entry changes it.
    /// `hide` is not part of it: narrowing needs no approval.
    pub fn digest(&self, workspace: &Path) -> String {
        let mut lines: Vec<String> = self
            .declared_read
            .iter()
            .map(|path| format!("read {path}"))
            .chain(
                self.declared_write
                    .iter()
                    .map(|path| format!("write {path}")),
            )
            .collect();
        lines.sort();
        lines.dedup();
        let mut hasher = Sha256::new();
        hasher.update(workspace.to_string_lossy().as_bytes());
        for line in lines {
            hasher.update(b"\n");
            hasher.update(line.as_bytes());
        }
        hex(&hasher.finalize())
    }

    /// The text of the approval card.
    pub fn approval_reason(&self) -> String {
        let mut out =
            format!("This workspace's {PROJECT_FILE} opens files the sandbox normally hides:");
        for path in &self.declared_read {
            if !self.declared_write.contains(path) {
                out.push_str(&format!("\n  read        {path}"));
            }
        }
        for path in &self.declared_write {
            out.push_str(&format!("\n  read/write  {path}"));
        }
        out
    }
}

/// Reads and validates `<workspace>/.robi/sandbox.toml`'s `[files]`.
///
/// `Ok(None)` when the file is absent or has no `[files]` entries.
pub fn load(workspace: &Path) -> Result<Option<Resolved>, FilesError> {
    let path = workspace.join(PROJECT_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(None);
    };
    let file: ProjectFile =
        toml::from_str(&text).map_err(|err| FilesError::Parse(err.to_string()))?;
    let table = file.files;
    if table == FilesTable::default() {
        return Ok(None);
    }
    resolve(workspace, &table).map(Some)
}

/// Validates every entry against the workspace.
pub fn resolve(workspace: &Path, table: &FilesTable) -> Result<Resolved, FilesError> {
    let root = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    let mut resolved = Resolved::default();
    for raw in &table.allow_read {
        let declared = normalise(raw)?;
        if let Some(entry) = entry(&root, &declared)? {
            resolved.allow_read.push(entry);
        }
        push_unique(&mut resolved.declared_read, declared);
    }
    for raw in &table.allow_write {
        let declared = normalise(raw)?;
        if declared == ".git" || declared.starts_with(".git/") {
            return Err(FilesError::GitWrite(raw.clone()));
        }
        if let Some(entry) = entry(&root, &declared)? {
            // A symlink can rename the path; the check runs on where it lands.
            if entry.relative == ".git" || entry.relative.starts_with(".git/") {
                return Err(FilesError::GitWrite(raw.clone()));
            }
            resolved.allow_write.push(entry);
        }
        push_unique(&mut resolved.declared_write, declared);
    }
    for raw in &table.hide {
        let declared = normalise(raw)?;
        if let Some(entry) = entry(&root, &declared)? {
            resolved.hide.push(entry);
        }
    }
    Ok(resolved)
}

/// Trims, drops a leading `./` and a trailing `/`, and refuses anything that is
/// not a plain relative path.
fn normalise(raw: &str) -> Result<String, FilesError> {
    let trimmed = raw.trim();
    if trimmed
        .chars()
        .any(|ch| matches!(ch, '*' | '?' | '[' | ']' | '{' | '}'))
    {
        return Err(FilesError::Pattern(raw.to_owned()));
    }
    if trimmed.is_empty() || trimmed.starts_with('/') || trimmed.starts_with('~') {
        return Err(FilesError::NotRelative(raw.to_owned()));
    }
    let mut parts = Vec::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => return Err(FilesError::Outside(raw.to_owned())),
            Component::RootDir | Component::Prefix(_) => {
                return Err(FilesError::NotRelative(raw.to_owned()))
            }
        }
    }
    if parts.is_empty() {
        return Err(FilesError::NotRelative(raw.to_owned()));
    }
    Ok(parts.join("/"))
}

/// Resolves one declared path. Symlinks are followed, and a target outside the
/// workspace is refused rather than opened.
fn entry(root: &Path, declared: &str) -> Result<Option<Entry>, FilesError> {
    let joined = root.join(declared);
    if std::fs::symlink_metadata(&joined).is_err() {
        return Ok(None);
    }
    let Ok(canonical) = joined.canonicalize() else {
        // A dangling symlink: nothing to open, and nothing to hide.
        return Ok(None);
    };
    let Ok(relative) = canonical.strip_prefix(root) else {
        return Err(FilesError::Outside(declared.to_owned()));
    };
    let relative = to_slash(relative);
    if relative.is_empty() {
        // The workspace root itself is not a file to open.
        return Err(FilesError::Outside(declared.to_owned()));
    }
    Ok(Some(Entry {
        declared: declared.to_owned(),
        relative,
        directory: canonical.is_dir(),
    }))
}

fn to_slash(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether `digest` is in the stored grant list.
pub fn granted(stored: &str, digest: &str) -> bool {
    stored.split_whitespace().any(|entry| entry == digest)
}

/// The stored grant list with `digest` added.
pub fn with_grant(stored: &str, digest: &str) -> String {
    let mut entries: Vec<&str> = stored.split_whitespace().collect();
    if !entries.contains(&digest) {
        entries.push(digest);
    }
    entries.join(" ")
}

/// The canonical workspace, the form [`Resolved::digest`] hashes.
pub fn canonical_root(workspace: &Path) -> PathBuf {
    workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sandbox::masks::testing::scratch_dir;

    fn write(root: &Path, relative: &str, text: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn table(read: &[&str], write: &[&str], hide: &[&str]) -> FilesTable {
        let owned = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect();
        FilesTable {
            allow_read: owned(read),
            allow_write: owned(write),
            hide: owned(hide),
        }
    }

    #[test]
    fn an_absent_file_or_table_contributes_nothing() {
        let root = scratch_dir("files-absent");
        assert_eq!(load(&root).unwrap(), None);
        write(&root, PROJECT_FILE, "memory_mb = 8192\n");
        assert_eq!(load(&root).unwrap(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_table_reads_beside_the_container_fields() {
        let root = scratch_dir("files-parse");
        write(&root, ".env.local", "A=1\n");
        write(
            &root,
            PROJECT_FILE,
            "memory_mb = 8192\n[files]\nallow_read = [\".env.local\"]\n",
        );
        let resolved = load(&root).unwrap().unwrap();
        assert_eq!(resolved.allow_read.len(), 1);
        assert_eq!(resolved.allow_read[0].pattern(), r"^\.env\.local$");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unknown_files_field_is_a_parse_error() {
        let root = scratch_dir("files-unknown");
        write(&root, PROJECT_FILE, "[files]\nallow = [\".env\"]\n");
        assert!(matches!(load(&root), Err(FilesError::Parse(_))));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_glob_or_an_absolute_path_is_refused() {
        let root = scratch_dir("files-literal");
        for (entry, expect) in [
            ("**/.env.local", "pattern"),
            ("/etc/hosts", "relative"),
            ("~/.aws/credentials", "relative"),
            ("../sibling/.env", "outside"),
        ] {
            let error = resolve(&root, &table(&[entry], &[], &[])).unwrap_err();
            let message = error.to_string();
            assert!(message.contains(expect), "{entry}: {message}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_out_of_the_workspace_is_refused() {
        let root = scratch_dir("files-symlink");
        let outside = scratch_dir("files-symlink-target");
        write(&outside, "id_ed25519", "secret");
        std::os::unix::fs::symlink(outside.join("id_ed25519"), root.join(".env.local")).unwrap();
        let error = resolve(&root, &table(&[".env.local"], &[], &[])).unwrap_err();
        assert_eq!(error, FilesError::Outside(".env.local".to_owned()));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn git_cannot_be_opened_for_write() {
        let root = scratch_dir("files-git");
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let error = resolve(&root, &table(&[], &[".git/config"], &[])).unwrap_err();
        assert!(matches!(error, FilesError::GitWrite(_)));
        // Reading is not the concern: `.git` is readable already.
        assert!(resolve(&root, &table(&[".git"], &[], &[])).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_file_is_skipped_but_still_declared() {
        let root = scratch_dir("files-missing");
        let resolved = resolve(&root, &table(&[".env.local"], &[], &["seed.sql"])).unwrap();
        assert!(resolved.allow_read.is_empty());
        assert!(resolved.hide.is_empty());
        // Creating the file later must not ask again.
        assert!(resolved.opens_files());
        let before = resolved.digest(&root);
        write(&root, ".env.local", "A=1\n");
        let after = resolve(&root, &table(&[".env.local"], &[], &["seed.sql"])).unwrap();
        assert_eq!(after.allow_read.len(), 1);
        assert_eq!(after.digest(&root), before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_directory_entry_covers_the_files_under_it() {
        let root = scratch_dir("files-dir");
        write(&root, "config/dev.key", "k");
        let resolved = resolve(&root, &table(&["./config/"], &[], &[])).unwrap();
        assert_eq!(resolved.allow_read[0].declared, "config");
        assert_eq!(resolved.allow_read[0].pattern(), r"^config(/|$)");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_digest_changes_with_the_allow_lists_and_not_with_hide() {
        let root = Path::new("/work");
        let base = resolve(root, &table(&[".env.local"], &[], &[])).unwrap();
        let reordered = resolve(root, &table(&[".env.local", ".env.local"], &[], &["x"])).unwrap();
        let wider = resolve(root, &table(&[".env.local"], &[".env.local"], &[])).unwrap();
        let other = resolve(root, &table(&[".env.example"], &[], &[])).unwrap();
        assert_eq!(base.digest(root), reordered.digest(root));
        assert_ne!(base.digest(root), wider.digest(root));
        assert_ne!(base.digest(root), other.digest(root));
        assert_ne!(base.digest(root), base.digest(Path::new("/elsewhere")));
    }

    #[test]
    fn the_card_names_each_path_and_its_mode() {
        let resolved = resolve(
            Path::new("/work"),
            &table(&[".env.example", ".env.local"], &[".env.local"], &[]),
        )
        .unwrap();
        let reason = resolved.approval_reason();
        assert!(reason.contains("read        .env.example"), "{reason}");
        assert!(reason.contains("read/write  .env.local"), "{reason}");
        assert!(!reason.contains("read        .env.local"), "{reason}");
    }

    #[test]
    fn grants_are_a_space_separated_list() {
        let stored = with_grant("", "aa");
        let stored = with_grant(&stored, "bb");
        assert_eq!(with_grant(&stored, "aa"), "aa bb");
        assert!(granted(&stored, "bb"));
        assert!(!granted(&stored, "b"));
    }
}
