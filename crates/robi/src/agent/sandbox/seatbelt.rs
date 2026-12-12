//! Seatbelt policy. Rules are last-match-wins, so a later deny closes a file
//! that an earlier directory allow opened.

use std::fmt::Write as _;
use std::path::Path;

use super::profile::{
    credential_dirs, git_common_dir, grants_git_write, NetworkMode, Profile, WriteAccess,
};

pub fn seatbelt_policy(profile: &Profile) -> String {
    let read_only = profile.write == WriteAccess::ReadOnly;
    // The floor is a set of name regexes over every path. A session in its own
    // worktree opens the floor inside that tree only, so each floor deny carries
    // the exemption rather than a later allow that would also undo the deny lists.
    let exempt = (!profile.workspace_floor).then_some(profile.workspace.as_path());
    let floor = floor_regexes(profile, true);
    // A directory opened by name opens its contents: the re-close after it
    // leaves out the patterns that hide a directory's contents.
    let reclose = floor_regexes(profile, false);
    let mut out = String::new();
    out.push_str("(version 1)\n");
    out.push_str("(deny default)\n");
    out.push_str("(allow process*)\n");
    out.push_str("(allow signal (target same-sandbox))\n");
    out.push_str("(allow file-ioctl)\n");
    out.push_str("(allow sysctl-read)\n");
    out.push_str("(allow file-read* (subpath \"/\"))\n");
    for path in outside_denies(&profile.home) {
        deny_subpath(&mut out, &path);
    }
    allow_read(&mut out, "/private/var/select");
    allow_read(&mut out, "/var/select");
    // `/var` and `/tmp` are symlinks. The subpath deny blocks reading the link
    // itself, so a path such as `/var/select/developer_dir` never resolves.
    allow_literal_read(&mut out, "/var");
    allow_literal_read(&mut out, "/tmp");
    // The private temp directory stays writable in both modes: it belongs to
    // this call and is deleted when the call returns. A read-only profile that
    // also locked `/tmp` would break innocuous tools.
    if read_only {
        allow_read(&mut out, &profile.workspace);
    } else {
        allow_read_write(&mut out, &profile.workspace);
    }
    allow_read_write(&mut out, &profile.temp_dir);
    allow_metadata_ancestors(&mut out, &profile.temp_dir);
    allow_metadata_ancestors(&mut out, &profile.home);
    allow_metadata_ancestors(&mut out, &profile.workspace);
    // A linked worktree keeps its history in the main checkout's `.git`. Read
    // only, and before every deny so a session deny still closes it.
    let git_common = git_common_dir(&profile.workspace);
    if let Some(path) = &git_common {
        allow_read(&mut out, path);
        allow_metadata_ancestors(&mut out, path);
    }
    for path in &profile.toolchain_reads {
        allow_read(&mut out, path);
        allow_metadata_ancestors(&mut out, path);
    }
    for path in &profile.wide_reads {
        allow_read(&mut out, path);
        allow_metadata_ancestors(&mut out, path);
    }
    for path in &profile.wide_writes {
        if read_only {
            allow_read(&mut out, path);
        } else {
            allow_read_write(&mut out, path);
        }
        allow_metadata_ancestors(&mut out, path);
    }
    for path in credential_dirs(&profile.home) {
        deny_subpath(&mut out, &path);
    }
    // S9: the one directory Plan mode may write. Emitted after the credential
    // denies (so a workspace that is `$HOME` still opens `.robi/plans`) and
    // before the floor, the `.git` deny, and the session denies (so those win).
    for path in &profile.extra_writes {
        allow_read_write(&mut out, path);
        allow_metadata_ancestors(&mut out, path);
    }
    for pattern in &floor {
        deny_floor(&mut out, pattern, exempt);
    }
    for path in git_write_denies(&profile.workspace) {
        deny_write_subpath(&mut out, &path);
    }
    // A write grant of the whole main checkout does not open its `.git`. An
    // approved grant that names `.git` does.
    if let Some(path) = git_common.filter(|path| !grants_git_write(profile, path)) {
        deny_write_subpath(&mut out, &path);
    }
    for path in &profile.deny_reads {
        deny_read_subpath(&mut out, path);
    }
    for path in &profile.deny_writes {
        deny_write_subpath(&mut out, path);
    }
    for path in &profile.protected_read_dirs {
        allow_read(&mut out, path);
        for pattern in &reclose {
            deny_read_floor(&mut out, pattern, exempt);
        }
    }
    for path in &profile.protected_write_dirs {
        if read_only {
            allow_read(&mut out, path);
        } else {
            allow_read_write(&mut out, path);
        }
        for pattern in &reclose {
            deny_floor(&mut out, pattern, exempt);
        }
        if !is_git_path(path, &profile.workspace) {
            for path in git_write_denies(&profile.workspace) {
                deny_write_subpath(&mut out, &path);
            }
        }
    }
    for path in &profile.protected_read_files {
        allow_read(&mut out, path);
    }
    for path in &profile.protected_write_files {
        if read_only {
            allow_read(&mut out, path);
        } else {
            allow_read_write(&mut out, path);
        }
    }
    allow_read(&mut out, "/private/etc/ssl");
    allow_read(&mut out, "/etc/ssl");
    out.push_str("(allow file-read* (literal \"/dev/null\"))\n");
    out.push_str("(allow file-write* (literal \"/dev/null\"))\n");
    out.push_str("(deny network*)\n");
    if profile.network == NetworkMode::Unrestricted {
        out.push_str("(allow network*)\n");
    }
    out.push_str("(deny process-info* (target others))\n");
    out.push_str("(deny appleevent-send)\n");
    out
}

fn outside_denies(home: &Path) -> Vec<String> {
    let mut paths = vec![
        "/Users".to_owned(),
        "/private".to_owned(),
        "/var".to_owned(),
        "/tmp".to_owned(),
        "/Volumes".to_owned(),
    ];
    if let Some(home) = home.to_str() {
        if !home.is_empty() {
            paths.push(home.to_owned());
        }
    }
    paths
}

fn git_write_denies(workspace: &Path) -> Vec<std::path::PathBuf> {
    vec![workspace.join(".git")]
}

fn is_git_path(path: &Path, workspace: &Path) -> bool {
    let git = workspace.join(".git");
    path == git || path.starts_with(&git)
}

/// The built-in floor, then the profile's hide patterns. `contents` keeps the
/// patterns that hide a directory's contents.
///
/// A pattern anchored to the workspace is left out when the workspace's floor
/// is open: every path it names is inside the exempt tree.
fn floor_regexes(profile: &Profile, contents: bool) -> Vec<String> {
    let mut regexes = builtin_floor_regexes();
    for pattern in &profile.hide_patterns {
        if (pattern.anchored && !profile.workspace_floor) || (pattern.contents && !contents) {
            continue;
        }
        for regex in pattern.seatbelt_regexes(&profile.workspace) {
            if !regexes.contains(&regex) {
                regexes.push(regex);
            }
        }
    }
    regexes
}

fn builtin_floor_regexes() -> Vec<String> {
    [
        r#".*/\.[Ee][Nn][Vv]$"#,
        r#".*/\.[Ee][Nn][Vv]\.[^/]+"#,
        r#".*/[^/]*\.[Pp][Ee][Mm]$"#,
        r#".*/[^/]*\.[Kk][Ee][Yy]$"#,
        r#".*/[Ii][Dd]_[Rr][Ss][Aa]$"#,
        r#".*/[Ii][Dd]_[Ee][Dd]25519$"#,
        r#".*/[Cc][Rr][Ee][Dd][Ee][Nn][Tt][Ii][Aa][Ll][Ss]\.[Jj][Ss][Oo][Nn]$"#,
        r#".*/[Ss][Ee][Cc][Rr][Ee][Tt][Ss]\.[Jj][Ss][Oo][Nn]$"#,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

fn allow_read(out: &mut String, path: impl AsRef<Path>) {
    let _ = writeln!(out, "(allow file-read* (subpath {}))", quote(path.as_ref()));
}

fn allow_literal_read(out: &mut String, path: &str) {
    let _ = writeln!(out, "(allow file-read* (literal \"{path}\"))");
}

/// `lstat` of each parent of a path the profile allows.
///
/// Denies of `/Users` and `/private` block `realpath` of a child even when
/// that child is allowed. Metadata on the ancestors lets the walk finish. It
/// does not allow reading the files beside the allowed path.
fn allow_metadata_ancestors(out: &mut String, path: &Path) {
    let mut ancestors: Vec<&Path> = path.ancestors().skip(1).collect();
    ancestors.reverse();
    for ancestor in ancestors {
        if ancestor == Path::new("/") {
            continue;
        }
        let _ = writeln!(
            out,
            "(allow file-read-metadata (literal {}))",
            quote(ancestor)
        );
    }
}

fn allow_read_write(out: &mut String, path: impl AsRef<Path>) {
    allow_read(out, path.as_ref());
    let _ = writeln!(
        out,
        "(allow file-write* (subpath {}))",
        quote(path.as_ref())
    );
}

fn deny_subpath(out: &mut String, path: impl AsRef<Path>) {
    deny_read_subpath(out, path.as_ref());
    deny_write_subpath(out, path.as_ref());
}

fn deny_read_subpath(out: &mut String, path: impl AsRef<Path>) {
    let _ = writeln!(out, "(deny file-read* (subpath {}))", quote(path.as_ref()));
}

fn deny_write_subpath(out: &mut String, path: impl AsRef<Path>) {
    let _ = writeln!(out, "(deny file-write* (subpath {}))", quote(path.as_ref()));
}

fn deny_floor(out: &mut String, pattern: &str, exempt: Option<&Path>) {
    deny_read_floor(out, pattern, exempt);
    let _ = writeln!(out, "(deny file-write* {})", floor_filter(pattern, exempt));
}

fn deny_read_floor(out: &mut String, pattern: &str, exempt: Option<&Path>) {
    let _ = writeln!(out, "(deny file-read* {})", floor_filter(pattern, exempt));
}

/// One floor regex, minus the exempt subtree when there is one.
fn floor_filter(pattern: &str, exempt: Option<&Path>) -> String {
    match exempt {
        None => format!("(regex \"{pattern}\")"),
        Some(path) => format!(
            "(require-all (regex \"{pattern}\") (require-not (subpath {})))",
            quote(path)
        ),
    }
}

fn quote(path: &Path) -> String {
    let text = path.display().to_string().replace('\\', "\\\\");
    format!("\"{text}\"")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::agent::sandbox::profile::Profile;
    use crate::domain::settings::hide::HidePattern;

    fn profile() -> Profile {
        Profile {
            sandboxed: true,
            write: WriteAccess::ReadWrite,
            workspace: PathBuf::from("/work/app"),
            workspace_floor: true,
            home: PathBuf::from("/Users/ada"),
            temp_dir: PathBuf::from("/private/var/folders/robi"),
            cwd: PathBuf::from("/work/app"),
            network: NetworkMode::Deny,
            env: Vec::new(),
            toolchain_reads: vec![PathBuf::from("/Users/ada/.cargo/bin")],
            wide_reads: vec![PathBuf::from("/Users/ada/code/gopi")],
            wide_writes: Vec::new(),
            extra_writes: Vec::new(),
            protected_read_files: vec![PathBuf::from("/work/app/.env")],
            protected_write_files: Vec::new(),
            protected_read_dirs: vec![PathBuf::from("/Users/ada/.ssh")],
            protected_write_dirs: Vec::new(),
            deny_reads: vec![PathBuf::from("/work/app/build")],
            deny_writes: Vec::new(),
            hide_patterns: Vec::new(),
        }
    }

    #[test]
    fn the_floor_comes_after_the_workspace_and_a_file_grant_comes_last() {
        let policy = seatbelt_policy(&profile());
        let workspace = policy
            .find("(allow file-write* (subpath \"/work/app\"))")
            .unwrap();
        let env_deny = policy
            .find("(deny file-read* (regex \".*/\\.[Ee][Nn][Vv]$\"))")
            .unwrap();
        let file_grant = policy
            .find("(allow file-read* (subpath \"/work/app/.env\"))")
            .unwrap();
        let home_deny = policy
            .find("(deny file-read* (subpath \"/Users/ada\"))")
            .unwrap();
        let outside = policy
            .find("(allow file-read* (subpath \"/Users/ada/code/gopi\"))")
            .unwrap();
        assert!(home_deny < workspace);
        assert!(workspace < env_deny);
        assert!(env_deny < file_grant);
        assert!(home_deny < outside);
        assert!(policy.contains("(allow file-read-metadata (literal \"/private\"))"));
        assert!(policy.contains("(allow file-read-metadata (literal \"/private/var\"))"));
        assert!(policy.contains("(allow file-read-metadata (literal \"/private/var/folders\"))"));
        let private_deny = policy
            .find("(deny file-read* (subpath \"/private\"))")
            .unwrap();
        let private_meta = policy
            .find("(allow file-read-metadata (literal \"/private\"))")
            .unwrap();
        assert!(private_deny < private_meta);
        let users_deny = policy
            .find("(deny file-read* (subpath \"/Users\"))")
            .unwrap();
        let users_meta = policy
            .find("(allow file-read-metadata (literal \"/Users\"))")
            .unwrap();
        assert!(users_deny < users_meta);
        assert!(policy.contains("(allow file-read* (subpath \"/var/select\"))"));
        let var_deny = policy.find("(deny file-read* (subpath \"/var\"))").unwrap();
        let var_select = policy
            .find("(allow file-read* (subpath \"/var/select\"))")
            .unwrap();
        assert!(var_deny < var_select);
        let var_link = policy
            .find("(allow file-read* (literal \"/var\"))")
            .unwrap();
        assert!(var_deny < var_link);
        assert!(policy.contains("(deny file-write* (subpath \"/work/app/.git\"))"));
        assert!(policy.contains("(deny network*)"));
        assert!(!policy.contains("(allow network*)"));
    }

    #[test]
    fn a_worktree_profile_exempts_its_tree_from_every_floor_deny() {
        let mut profile = profile();
        profile.workspace = PathBuf::from("/work/app/.robi/worktrees/0193ab12");
        profile.workspace_floor = false;
        let policy = seatbelt_policy(&profile);
        assert!(
            !policy.contains("(deny file-read* (regex"),
            "an unscoped floor deny is left:\n{policy}"
        );
        assert!(policy.contains(
            "(deny file-read* (require-all (regex \".*/\\.[Ee][Nn][Vv]$\") \
             (require-not (subpath \"/work/app/.robi/worktrees/0193ab12\"))))"
        ));
        // The deny lists and the credential trees are untouched.
        assert!(policy.contains("(deny file-read* (subpath \"/work/app/build\"))"));
        assert!(policy.contains("(deny file-read* (subpath \"/Users/ada/.ssh\"))"));
    }

    #[test]
    fn a_protected_directory_is_reclosed_by_the_floor() {
        let policy = seatbelt_policy(&profile());
        let open = policy
            .find("(allow file-read* (subpath \"/Users/ada/.ssh\"))")
            .unwrap();
        let again = policy
            .rfind("(deny file-read* (regex \".*/[Ii][Dd]_[Rr][Ss][Aa]$\"))")
            .unwrap();
        assert!(open < again);
    }

    #[test]
    fn hide_patterns_join_the_floor_and_a_file_grant_still_wins() {
        let mut profile = profile();
        profile.hide_patterns = ["*.secret", "config/prod.yml"]
            .into_iter()
            .map(|raw| HidePattern::parse(raw).unwrap().unwrap())
            .collect();
        profile.protected_read_files = vec![PathBuf::from("/work/app/a.secret")];
        let policy = seatbelt_policy(&profile);
        let name = policy
            .find("(deny file-read* (regex \".*/[^/]*\\.[Ss][Ee][Cc][Rr][Ee][Tt]$\"))")
            .expect("the name pattern is denied");
        assert!(policy.contains(
            "(deny file-write* (regex \"^/work/app/[Cc][Oo][Nn][Ff][Ii][Gg]/[Pp][Rr][Oo][Dd]\\.[Yy][Mm][Ll]$\"))"
        ));
        let builtin = policy
            .find("(deny file-read* (regex \".*/\\.[Ee][Nn][Vv]$\"))")
            .unwrap();
        let grant = policy
            .find("(allow file-read* (subpath \"/work/app/a.secret\"))")
            .unwrap();
        assert!(builtin < name);
        assert!(name < grant);
    }

    #[test]
    fn a_worktree_profile_exempts_its_tree_from_hide_patterns() {
        let mut profile = profile();
        profile.workspace = PathBuf::from("/work/app/.robi/worktrees/0193ab12");
        profile.workspace_floor = false;
        profile.hide_patterns = ["*.secret", "config/prod.yml"]
            .into_iter()
            .map(|raw| HidePattern::parse(raw).unwrap().unwrap())
            .collect();
        let policy = seatbelt_policy(&profile);
        assert!(policy.contains(
            "(deny file-read* (require-all (regex \".*/[^/]*\\.[Ss][Ee][Cc][Rr][Ee][Tt]$\") \
             (require-not (subpath \"/work/app/.robi/worktrees/0193ab12\"))))"
        ));
        // Anchored to the tree, so nothing is left to deny.
        assert!(!policy.contains("[Pp][Rr][Oo][Dd]"));
    }

    #[test]
    fn a_directory_opened_by_name_is_not_reclosed_by_a_contents_pattern() {
        let mut profile = profile();
        profile.hide_patterns = vec![HidePattern::parse("vault/").unwrap().unwrap()];
        profile.protected_read_dirs = vec![PathBuf::from("/work/app/conf/vault")];
        let policy = seatbelt_policy(&profile);
        let contents = "(deny file-read* (regex \"^/work/app/([^/]+/)*[Vv][Aa][Uu][Ll][Tt]/\"))";
        let deny = policy.find(contents).expect("the contents are denied");
        let open = policy
            .find("(allow file-read* (subpath \"/work/app/conf/vault\"))")
            .unwrap();
        assert!(deny < open);
        assert_eq!(policy.rfind(contents), Some(deny), "re-closed:\n{policy}");
    }

    #[test]
    fn a_profile_without_hide_patterns_emits_only_the_builtin_floor() {
        let policy = seatbelt_policy(&profile());
        assert_eq!(
            policy.matches("(deny file-read* (regex").count(),
            builtin_floor_regexes().len() * 2,
            "the floor and the protected directory's re-close"
        );
    }

    #[test]
    fn unrestricted_network_is_allowed_after_the_deny() {
        let mut profile = profile();
        profile.network = NetworkMode::Unrestricted;
        let policy = seatbelt_policy(&profile);
        let deny = policy.find("(deny network*)").unwrap();
        let allow = policy.find("(allow network*)").unwrap();
        assert!(deny < allow);
    }

    #[test]
    fn a_read_only_profile_cannot_write_the_workspace_or_git() {
        let mut profile = profile();
        profile.write = WriteAccess::ReadOnly;
        let policy = seatbelt_policy(&profile);
        assert!(!policy.contains("(allow file-write* (subpath \"/work/app\"))"));
        assert!(policy.contains("(allow file-read* (subpath \"/work/app\"))"));
        assert!(policy.contains("(deny file-write* (subpath \"/work/app/.git\"))"));
        // The private temp directory belongs to the call, so it stays writable.
        assert!(policy.contains("(allow file-write* (subpath \"/private/var/folders/robi\"))"));
    }

    /// S9: Plan's one writable directory, emitted in both modes and ordered so
    /// the credential deny, the floor, and the `.git` deny still win.
    #[test]
    fn extra_writes_are_writable_and_the_later_denies_still_win() {
        for write in [WriteAccess::ReadOnly, WriteAccess::ReadWrite] {
            let mut profile = profile();
            profile.write = write;
            profile.extra_writes = vec![PathBuf::from("/work/app/.robi/plans")];
            let policy = seatbelt_policy(&profile);
            let allow = policy
                .find("(allow file-write* (subpath \"/work/app/.robi/plans\"))")
                .expect("the plans directory is writable");
            let credentials = policy
                .find("(deny file-read* (subpath \"/Users/ada/.ssh\"))")
                .unwrap();
            let floor = policy
                .find("(deny file-read* (regex \".*/\\.[Ee][Nn][Vv]$\"))")
                .unwrap();
            let git = policy
                .find("(deny file-write* (subpath \"/work/app/.git\"))")
                .unwrap();
            assert!(credentials < allow, "{write:?}");
            assert!(allow < floor, "{write:?}");
            assert!(allow < git, "{write:?}");
        }
    }

    /// The workspace may be `$HOME`, where `.robi` is also the credential deny.
    #[test]
    fn a_plans_directory_under_the_home_workspace_opens_after_the_credential_deny() {
        let mut profile = profile();
        profile.write = WriteAccess::ReadOnly;
        profile.workspace = PathBuf::from("/Users/ada");
        profile.extra_writes = vec![PathBuf::from("/Users/ada/.robi/plans")];
        let policy = seatbelt_policy(&profile);
        let credential = policy
            .find("(deny file-read* (subpath \"/Users/ada/.robi\"))")
            .unwrap();
        let plans = policy
            .find("(allow file-write* (subpath \"/Users/ada/.robi/plans\"))")
            .unwrap();
        assert!(credential < plans);
        // Nothing else under `~/.robi` is opened.
        assert!(!policy.contains("(allow file-write* (subpath \"/Users/ada/.robi\"))"));
    }
}
