//! The paths a mount-based sandbox must hide, whatever the mechanism.
//!
//! Bubblewrap and the container sandbox both start from mounts and need the same
//! list: every protected file inside a mounted tree, and every credential
//! directory a mounted tree contains. `bwrap` emits one `--ro-bind /dev/null` or
//! `--tmpfs` per path. The container emits one read-only bind or tmpfs per path.
//! Keeping the walk here is what stops the two lists from drifting apart.
//! Seatbelt does not use it: its policy denies the same names by regex.
//!
//! The walk is filesystem work. Callers run it on the blocking pool.

use std::path::{Path, PathBuf};

use super::profile::{credential_dirs, floor_file_name, HideMatcher, Profile};
use crate::domain::settings::hide::HidePattern;

/// Directories the walk does not descend into.
///
/// A build output holds generated files that the floor does not need to hide, and
/// descending into `target/` or `node_modules/` would cost thousands of `stat`
/// calls on every command.
const SKIP_DIRS: &[&str] = &["target", "node_modules", "dist", "vendor"];

/// Upper bound on directories visited, across the workspace and every granted
/// directory. A tree past it refuses the command rather than spending seconds per
/// `shell` call.
pub const MAX_VISITED: usize = 20_000;

/// Every path a mount-based sandbox hides: protected files and credential
/// directories, as absolute paths.
///
/// Three sources, in this order:
///
/// - the workspace, when `workspace_floor` is set. A session in its own worktree
///   opens the floor inside its tree, so the tree is not walked;
/// - every directory the profile grants outside the workspace. The floor applies
///   there for every session, as it does under Seatbelt, so a read grant on
///   `../other-repo` does not open `../other-repo/.env`;
/// - every credential directory (`~/.ssh`, `~/.robi`, and the rest) that lies
///   strictly inside the workspace or a granted directory, so a grant of `~`
///   does not open them.
///
/// A path the profile opened explicitly is left alone: the grant wins over the
/// floor, and re-hiding it here would contradict the profile.
pub fn floor_files(profile: &Profile) -> Result<Vec<PathBuf>, String> {
    // Anchored patterns only name paths in the workspace, which is not walked
    // when its floor is open.
    let applies = |pattern: &&HidePattern| profile.workspace_floor || !pattern.anchored;
    let mut walk = Walk {
        profile,
        visited: 0,
        found: Vec::new(),
        hidden_files: HideMatcher::new(profile.hide_patterns.iter().filter(applies)),
        hidden_names: HideMatcher::new(
            profile
                .hide_patterns
                .iter()
                .filter(applies)
                .filter(|pattern| !pattern.contents),
        ),
        hidden_dirs: HideMatcher::new(
            profile
                .hide_patterns
                .iter()
                .filter(applies)
                .filter(|pattern| pattern.contents),
        ),
    };
    if profile.workspace_floor {
        walk.dir(&profile.workspace)?;
    }
    for root in granted_dirs(profile) {
        if root.starts_with(&profile.workspace) {
            // Inside the workspace: already walked, or opened with the floor.
            continue;
        }
        walk.dir(&root)?;
    }
    let mut found = walk.found;
    for dir in contained_credential_dirs(profile) {
        if !found.contains(&dir) {
            found.push(dir);
        }
    }
    Ok(found)
}

/// Every directory the profile mounts beside the workspace.
///
/// The toolchain roots are left out: they are read-only language installs, the
/// container does not mount them, and walking `~/.rustup` would spend the whole
/// visit budget.
fn granted_dirs(profile: &Profile) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for path in profile
        .extra_writes
        .iter()
        .chain(&profile.wide_writes)
        .chain(&profile.wide_reads)
        .chain(&profile.protected_write_dirs)
        .chain(&profile.protected_read_dirs)
    {
        if path.is_dir() && !dirs.contains(path) {
            dirs.push(path.clone());
        }
    }
    dirs
}

/// Credential directories strictly inside the workspace or a granted directory,
/// that the profile did not open by name.
fn contained_credential_dirs(profile: &Profile) -> Vec<PathBuf> {
    // Canonical on both sides, so `~` spelled through a symlink still contains
    // `~/.ssh`.
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let mut roots = vec![canonical(&profile.workspace)];
    roots.extend(granted_dirs(profile).iter().map(|dir| canonical(dir)));
    let opened = |dir: &PathBuf| {
        profile
            .protected_read_dirs
            .iter()
            .chain(&profile.protected_write_dirs)
            .any(|open| canonical(open) == *dir)
    };
    let mut found = Vec::new();
    for dir in credential_dirs(&profile.home) {
        if !dir.is_dir() {
            continue;
        }
        let dir = canonical(&dir);
        if opened(&dir) {
            continue;
        }
        let inside = roots
            .iter()
            .any(|root| dir != *root && dir.starts_with(root));
        if inside && !found.contains(&dir) {
            found.push(dir);
        }
    }
    found
}

struct Walk<'a> {
    profile: &'a Profile,
    visited: usize,
    found: Vec<PathBuf>,
    /// Hide patterns a file is checked against.
    hidden_files: HideMatcher,
    /// The same, without the patterns for a directory's contents: for a file
    /// inside a directory the profile opened.
    hidden_names: HideMatcher,
    /// Hide patterns that cover a directory's contents.
    hidden_dirs: HideMatcher,
}

impl Walk<'_> {
    /// Whether a hide pattern for a directory's contents hides `dir`.
    ///
    /// Not when the profile opened the directory, or a path inside it, by name:
    /// the grant wins, and the files under it are checked one by one instead.
    fn hidden_directory(&self, dir: &Path) -> bool {
        let profile = self.profile;
        if self.inside_opened_dir(dir) || !self.hidden_dirs.matches(dir, &profile.workspace) {
            return false;
        }
        !profile
            .protected_read_dirs
            .iter()
            .chain(&profile.protected_write_dirs)
            .chain(&profile.protected_read_files)
            .chain(&profile.protected_write_files)
            .any(|open| open.starts_with(dir))
    }

    /// Whether a hide pattern hides the file at `path`.
    fn hidden_file(&self, path: &Path) -> bool {
        let matcher = if self.inside_opened_dir(path) {
            &self.hidden_names
        } else {
            &self.hidden_files
        };
        floor_file_name(path) || matcher.matches(path, &self.profile.workspace)
    }

    /// Whether `path` is under a directory the profile opened by name. Inside
    /// one, a pattern for a directory's contents no longer applies.
    fn inside_opened_dir(&self, path: &Path) -> bool {
        self.profile
            .protected_read_dirs
            .iter()
            .chain(&self.profile.protected_write_dirs)
            .any(|open| path != open && path.starts_with(open))
    }

    fn dir(&mut self, root: &Path) -> Result<(), String> {
        let profile = self.profile;
        let worktrees = crate::agent::worktree::paths::workspace_dir(&profile.workspace);
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            self.visited += 1;
            if self.visited > MAX_VISITED {
                return Err(
                    "sandbox could not be applied: the workspace is too large to hide secret files"
                        .to_owned(),
                );
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if path.is_dir() {
                    // Session worktrees: a root session is denied the directory, and
                    // walking every tree would spend the visit budget on copies. A
                    // grant that contains the workspace skips the workspace too: it
                    // was walked already, or its floor is open.
                    if path == worktrees || path == profile.workspace {
                        continue;
                    }
                    // A hide pattern for a directory's contents hides the whole
                    // directory, unless the profile opened it by name.
                    if self.hidden_directory(&path) {
                        if !self.found.contains(&path) {
                            self.found.push(path);
                        }
                        continue;
                    }
                    if !SKIP_DIRS.contains(&name) {
                        pending.push(path);
                    }
                    continue;
                }
                if profile
                    .protected_read_files
                    .iter()
                    .any(|open| open == &path)
                    || profile
                        .protected_write_files
                        .iter()
                        .any(|open| open == &path)
                {
                    continue;
                }
                if self.hidden_file(&path) && !self.found.contains(&path) {
                    self.found.push(path);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::path::PathBuf;

    /// A scratch directory under `target/`, inside the workspace.
    ///
    /// Not `std::env::temp_dir()`: the test run may itself be sandboxed, and a
    /// nested sandbox denies writes outside the workspace.
    pub fn scratch_dir(name: &str) -> PathBuf {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // `.robi` holds a project's `sandbox.toml`; every scratch workspace has one.
        std::fs::create_dir_all(root.join(".robi")).expect("create the scratch directory");
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sandbox::masks::testing::scratch_dir;
    use crate::agent::sandbox::profile::{NetworkMode, WriteAccess};
    use crate::domain::settings::hide::HidePattern;

    fn profile(workspace: PathBuf) -> Profile {
        Profile {
            sandboxed: true,
            write: WriteAccess::ReadWrite,
            workspace,
            workspace_floor: true,
            home: PathBuf::from("/home/ada"),
            temp_dir: PathBuf::from("/tmp/robi-call"),
            cwd: PathBuf::from("/work/app"),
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

    /// Creating a floor file needs a test process the sandbox does not confine.
    ///
    /// When the suite itself runs inside Robi's sandbox, writing `.env` is exactly
    /// what the floor forbids, so the test cannot build its fixture. Skipping is
    /// honest: the assertion still runs in CI, where the harness is not nested.
    fn try_write(path: &Path, body: &str) -> bool {
        std::fs::write(path, body).is_ok()
    }

    #[test]
    fn the_floor_walk_skips_session_worktrees() {
        let root = scratch_dir("masks-worktrees");
        let tree = root.join(".robi/worktrees/0193ab12");
        std::fs::create_dir_all(&tree).unwrap();
        if !try_write(&tree.join("server.pem"), "key") {
            return;
        }
        assert!(floor_files(&profile(root.clone())).unwrap().is_empty());
        // Walked as an ordinary workspace, the tree's file is on the floor.
        assert_eq!(
            floor_files(&profile(tree.clone())).unwrap(),
            vec![tree.join("server.pem")]
        );
        // The tree's own session opens the floor, so nothing is masked.
        let mut own = profile(tree.clone());
        own.workspace_floor = false;
        assert!(floor_files(&own).unwrap().is_empty());
    }

    #[test]
    fn secret_files_are_found_and_build_outputs_are_skipped() {
        let root = scratch_dir("masks-floor");
        if !try_write(&root.join(".env"), "TOKEN=1") {
            eprintln!("skipping: this test process is sandboxed against `.env` writes");
            return;
        }
        std::fs::write(root.join("id_rsa"), "key").unwrap();
        std::fs::write(root.join("main.rs"), "fn main() {}").unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("target/.env"), "generated").unwrap();

        let mut found = floor_files(&profile(root.clone())).unwrap();
        found.sort();
        let names: Vec<String> = found
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        // `main.rs` is ordinary workspace content. `target/.env` is skipped with
        // its parent directory, so the generated copy is not in the list either.
        assert_eq!(names, vec![".env".to_owned(), "id_rsa".to_owned()]);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_floor_applies_inside_a_grant_outside_the_workspace() {
        let root = scratch_dir("masks-outside-grant");
        let other = root.join("other-repo");
        std::fs::create_dir_all(other.join("config")).unwrap();
        if !try_write(&other.join(".env"), "TOKEN=1") {
            eprintln!("skipping: this test process is sandboxed against `.env` writes");
            return;
        }
        std::fs::write(other.join("config/server.key"), "key").unwrap();
        std::fs::write(other.join("README.md"), "docs").unwrap();
        let workspace = root.join("app");
        std::fs::create_dir_all(&workspace).unwrap();

        // A worktree session opens its own floor, and still gets the floor in
        // the grant: the floor applies outside the workspace for every session.
        for floor in [true, false] {
            let mut profile = profile(workspace.clone());
            profile.workspace_floor = floor;
            profile.wide_reads = vec![other.clone()];
            let mut found = floor_files(&profile).unwrap();
            found.sort();
            assert_eq!(
                found,
                vec![other.join(".env"), other.join("config/server.key")],
                "workspace_floor = {floor}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_credential_directory_inside_a_grant_is_hidden() {
        let root = scratch_dir("masks-credentials").canonicalize().unwrap();
        let home = root.join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join(".robi")).unwrap();
        let workspace = root.join("app");
        std::fs::create_dir_all(&workspace).unwrap();
        let mut profile = profile(workspace);
        profile.home = home.clone();
        profile.wide_reads = vec![home.clone()];

        let found = floor_files(&profile).unwrap();
        assert!(found.contains(&home.join(".ssh")), "{found:?}");
        assert!(found.contains(&home.join(".robi")), "{found:?}");

        // Opened by name, it stays open.
        profile.protected_read_dirs = vec![home.join(".ssh")];
        let found = floor_files(&profile).unwrap();
        assert!(!found.contains(&home.join(".ssh")), "{found:?}");
        assert!(found.contains(&home.join(".robi")), "{found:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_workspace_that_is_home_hides_its_credential_directories() {
        let root = scratch_dir("masks-home-workspace").canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".aws")).unwrap();
        let mut profile = profile(root.clone());
        profile.home = root.clone();
        profile.workspace_floor = false;
        // `scratch_dir` also made `.robi`, which as `~/.robi` is Robi's own state.
        let mut found = floor_files(&profile).unwrap();
        found.sort();
        assert_eq!(found, vec![root.join(".aws"), root.join(".robi")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn hide(raw: &[&str]) -> Vec<HidePattern> {
        raw.iter()
            .map(|raw| HidePattern::parse(raw).unwrap().unwrap())
            .collect()
    }

    #[test]
    fn hide_patterns_add_files_and_directories_to_the_floor() {
        let root = scratch_dir("masks-hide").canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src/main/resources")).unwrap();
        std::fs::create_dir_all(root.join("conf/vault/inner")).unwrap();
        std::fs::write(root.join("src/main/resources/application.properties"), "a").unwrap();
        std::fs::write(root.join("conf/db.secret"), "a").unwrap();
        std::fs::write(root.join("conf/vault/inner/key.txt"), "a").unwrap();
        std::fs::write(root.join("conf/readme.md"), "a").unwrap();
        let mut profile = profile(root.clone());
        profile.hide_patterns = hide(&["application.properties", "*.secret", "vault/"]);
        let mut found = floor_files(&profile).unwrap();
        found.sort();
        assert_eq!(
            found,
            vec![
                root.join("conf/db.secret"),
                root.join("conf/vault"),
                root.join("src/main/resources/application.properties"),
            ]
        );

        // Opened by name, each stays open, and so does what is under it.
        profile.protected_read_files = vec![root.join("conf/db.secret")];
        profile.protected_read_dirs = vec![root.join("conf/vault")];
        let found = floor_files(&profile).unwrap();
        assert_eq!(
            found,
            vec![root.join("src/main/resources/application.properties")]
        );

        // A file opened inside a hidden directory: the directory is not masked
        // whole, and its other files are.
        std::fs::write(root.join("conf/vault/inner/other.txt"), "a").unwrap();
        profile.protected_read_dirs.clear();
        profile.protected_read_files = vec![root.join("conf/vault/inner/key.txt")];
        let mut found = floor_files(&profile).unwrap();
        found.sort();
        assert_eq!(
            found,
            vec![
                root.join("conf/db.secret"),
                root.join("conf/vault/inner/other.txt"),
                root.join("src/main/resources/application.properties"),
            ]
        );

        // A session in its own worktree opens its tree to these too.
        let mut own = super::tests::profile(root.clone());
        own.workspace_floor = false;
        own.hide_patterns = hide(&["*.secret", "vault/"]);
        assert!(floor_files(&own).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_name_pattern_applies_inside_a_grant_outside_the_workspace() {
        let root = scratch_dir("masks-hide-grant").canonicalize().unwrap();
        let other = root.join("other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("app.secret"), "a").unwrap();
        let workspace = root.join("app");
        std::fs::create_dir_all(&workspace).unwrap();
        for floor in [true, false] {
            let mut profile = profile(workspace.clone());
            profile.workspace_floor = floor;
            profile.wide_reads = vec![other.clone()];
            // An anchored pattern names the workspace only.
            profile.hide_patterns = hide(&["*.secret", "other/app.secret"]);
            assert_eq!(
                floor_files(&profile).unwrap(),
                vec![other.join("app.secret")],
                "workspace_floor = {floor}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_explicit_grant_wins_over_the_floor() {
        let root = scratch_dir("masks-grant");
        let env = root.join(".env");
        if !try_write(&env, "TOKEN=1") {
            eprintln!("skipping: this test process is sandboxed against `.env` writes");
            return;
        }
        let mut profile = profile(root.clone());
        profile.protected_read_files = vec![env.clone()];

        let found = floor_files(&profile).unwrap();
        assert!(found.is_empty(), "found {found:?}");

        let _ = std::fs::remove_dir_all(&root);
    }
}
