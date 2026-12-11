//! Hide patterns: the user's own additions to the sandbox's secret-file floor.
//!
//! The global `path_deny` setting and the workspace's `[files].hide` both
//! write them. `path_deny` also takes literal paths, a line that starts with `/`
//! or `~/`: see [`parse_deny_lines`]. One glob per entry:
//!
//! - no `/` (`*.secret`, `application.properties`): a file or directory with
//!   that name, in any directory of the workspace or a grant;
//! - a `/` inside (`config/prod/*.yml`): that path, anchored to the workspace
//!   root;
//! - a trailing `/` or `/**` (`secrets/`, `config/local/**`): a directory and
//!   everything under it. A bare `secrets/` is that directory name anywhere in
//!   the workspace.
//!
//! `*` matches within one path segment, `?` one character, and `**` as a whole
//! segment any number of segments. Letters match either case, as the built-in
//! floor does, because the default macOS filesystem is case-insensitive.
//!
//! A pattern that hides a directory's contents is always anchored to the
//! workspace. An unanchored one only ever matches a path's last name, so a
//! parent directory of the workspace that happens to match cannot hide the
//! whole tree.
//!
//! Pure: this module turns a pattern into regexes. The sandbox emits them.

/// One validated pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidePattern {
    /// As written, trimmed, without a leading `./`.
    pub source: String,
    /// Whether the pattern is anchored to the workspace root.
    pub anchored: bool,
    /// Whether the pattern also hides everything under a matching directory.
    pub contents: bool,
    /// The regex body: case-folded, no anchors. POSIX-compatible, so Seatbelt
    /// and the `regex` crate read it the same way.
    body: String,
}

impl HidePattern {
    /// Validates one entry. `None` for a blank line.
    pub fn parse(raw: &str) -> Result<Option<Self>, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.starts_with('/') || trimmed.starts_with('~') {
            return Err(format!(
                "hide pattern `{trimmed}` must be relative to the workspace, or a file name"
            ));
        }
        if let Some(ch) = trimmed
            .chars()
            .find(|ch| matches!(ch, '[' | ']' | '{' | '}' | '!' | '\\' | '"') || ch.is_control())
        {
            return Err(format!(
                "hide pattern `{trimmed}` uses `{ch}`, which is not supported: use `*`, `?`, or `**`"
            ));
        }
        let source = trimmed.strip_prefix("./").unwrap_or(trimmed);
        let trailing_slash = source.ends_with('/');
        let stripped = source.trim_end_matches('/');
        let mut segments: Vec<&str> = stripped.split('/').collect();
        if segments.iter().any(|segment| segment.is_empty()) {
            return Err(format!(
                "hide pattern `{trimmed}` has an empty path segment"
            ));
        }
        for segment in &segments {
            if *segment == "." || *segment == ".." {
                return Err(format!(
                    "hide pattern `{trimmed}` must stay inside the workspace"
                ));
            }
            if segment.contains("**") && *segment != "**" {
                return Err(format!(
                    "hide pattern `{trimmed}`: `**` must be a whole path segment"
                ));
            }
        }
        if segments.iter().all(|segment| *segment == "**") {
            return Err(format!("hide pattern `{trimmed}` would hide everything"));
        }
        let inner_slash = segments.len() > 1;
        let mut contents = trailing_slash;
        while segments.len() > 1 && segments.last() == Some(&"**") {
            segments.pop();
            contents = true;
        }
        // A directory's contents are only ever hidden from the workspace down: a
        // bare `secrets/` is `**/secrets/**`.
        let anchored = inner_slash || contents;
        let mut body = body(&segments);
        if contents && !inner_slash {
            body.insert_str(0, ANY_DIRS);
        }
        Ok(Some(Self {
            source: source.to_owned(),
            anchored,
            contents,
            body,
        }))
    }

    /// The `PathFilter` deny over a workspace-relative path.
    pub fn relative_regex(&self) -> String {
        let end = if self.contents { "(/|$)" } else { "$" };
        if self.anchored {
            format!("^{}{end}", self.body)
        } else {
            format!("(^|/){}{end}", self.body)
        }
    }

    /// Seatbelt regexes over absolute paths: the match, and when the pattern
    /// hides a directory's contents, what is under it. Seatbelt's regex has no
    /// portable `(/|$)`, so these are two.
    ///
    /// `workspace` anchors a rooted pattern. It is written literally, not
    /// case-folded: it is the canonical path the kernel checks.
    pub fn seatbelt_regexes(&self, workspace: &std::path::Path) -> Vec<String> {
        let prefix = if self.anchored {
            format!("^{}/", escape_literal(&workspace.display().to_string()))
        } else {
            ".*/".to_owned()
        };
        let mut out = vec![format!("{prefix}{}$", self.body)];
        if self.contents {
            out.push(format!("{prefix}{}/", self.body));
        }
        out
    }
}

/// Zero or more whole directories, each with its slash.
const ANY_DIRS: &str = "([^/]+/)*";

/// One `path_deny` value, split by the kind of line.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DenyLines {
    /// Relative lines: hide patterns, which join the floor.
    pub patterns: Vec<HidePattern>,
    /// Lines that start with `/` or `~/`: literal paths, as written. Denied like
    /// a session `deny_read` and `deny_write`, in every session.
    pub paths: Vec<String>,
}

/// Every line of a `path_deny` value, or the first error.
pub fn parse_deny_lines(value: &str) -> Result<DenyLines, String> {
    let mut lines = DenyLines::default();
    for line in value.lines() {
        match deny_line(line)? {
            Some(DenyLine::Path(path)) if !lines.paths.contains(&path) => lines.paths.push(path),
            Some(DenyLine::Pattern(pattern)) if !lines.patterns.contains(&pattern) => {
                lines.patterns.push(pattern)
            }
            _ => {}
        }
    }
    Ok(lines)
}

/// Every valid line of a `path_deny` value. A bad line is skipped and logged:
/// the settings API refuses one on write, so only a hand edit gets here.
pub fn parse_deny_lines_lenient(value: &str) -> DenyLines {
    let mut lines = DenyLines::default();
    for line in value.lines() {
        match deny_line(line) {
            Ok(Some(DenyLine::Path(path))) if !lines.paths.contains(&path) => {
                lines.paths.push(path)
            }
            Ok(Some(DenyLine::Pattern(pattern))) if !lines.patterns.contains(&pattern) => {
                lines.patterns.push(pattern)
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "ignoring a path_deny line"),
        }
    }
    lines
}

enum DenyLine {
    Path(String),
    Pattern(HidePattern),
}

fn deny_line(raw: &str) -> Result<Option<DenyLine>, String> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with('/') || trimmed.starts_with('~')) {
        return Ok(HidePattern::parse(trimmed)?.map(DenyLine::Pattern));
    }
    if trimmed.starts_with('~') && trimmed != "~" && !trimmed.starts_with("~/") {
        return Err(format!(
            "path_deny line `{trimmed}`: only your own home directory, `~/`, is expanded"
        ));
    }
    if trimmed.contains(['*', '?', '[', ']', '{', '}']) {
        return Err(format!(
            "path_deny line `{trimmed}`: a path starting with / or ~/ is taken literally. \
             Write a pattern relative to the workspace instead, such as *.secret"
        ));
    }
    if trimmed.trim_end_matches('/').is_empty() || trimmed.trim_end_matches('/') == "~" {
        return Err(format!(
            "path_deny line `{trimmed}` would deny everything it contains"
        ));
    }
    Ok(Some(DenyLine::Path(trimmed.to_owned())))
}

/// Whether a `[files].hide` entry is a pattern rather than a literal workspace
/// path: it has `*` or `?`. A literal entry keeps its own rule, which hides the
/// path in every session, a session's own worktree included.
pub fn is_pattern(raw: &str) -> bool {
    raw.contains(['*', '?'])
}

fn body(segments: &[&str]) -> String {
    let mut out = String::new();
    for (index, segment) in segments.iter().enumerate() {
        let last = index + 1 == segments.len();
        if *segment == "**" {
            out.push_str(ANY_DIRS);
            continue;
        }
        for ch in segment.chars() {
            match ch {
                '*' => out.push_str("[^/]*"),
                '?' => out.push_str("[^/]"),
                ch if ch.is_ascii_alphabetic() => {
                    out.push('[');
                    out.push(ch.to_ascii_uppercase());
                    out.push(ch.to_ascii_lowercase());
                    out.push(']');
                }
                ch => push_escaped(&mut out, ch),
            }
        }
        if !last {
            out.push('/');
        }
    }
    out
}

fn escape_literal(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        push_escaped(&mut out, ch);
    }
    out
}

fn push_escaped(out: &mut String, ch: char) {
    if ".+()|^$*?[]{}\\".contains(ch) {
        out.push('\\');
    }
    out.push(ch);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(raw: &str) -> HidePattern {
        HidePattern::parse(raw).unwrap().unwrap()
    }

    fn matches(raw: &str, path: &str) -> bool {
        regex::Regex::new(&pattern(raw).relative_regex())
            .unwrap()
            .is_match(path)
    }

    #[test]
    fn a_bare_name_matches_in_any_directory() {
        assert!(matches("application.properties", "application.properties"));
        assert!(matches(
            "application.properties",
            "src/main/resources/application.properties"
        ));
        assert!(matches(
            "application.properties",
            "a/APPLICATION.Properties"
        ));
        assert!(!matches(
            "application.properties",
            "application.properties.bak"
        ));
        assert!(!matches(
            "application.properties",
            "myapplication.properties"
        ));
    }

    #[test]
    fn a_star_stays_inside_one_segment() {
        assert!(matches("*.secret", "x.secret"));
        assert!(matches("*.secret", "deep/dir/x.secret"));
        assert!(!matches("*.secret", "x.secret.txt"));
        assert!(!matches("*.secret", "x.secrets"));
    }

    #[test]
    fn a_bare_name_does_not_hide_what_is_under_it() {
        // Only the last name: a parent directory of the workspace that matches
        // must not hide the tree.
        assert!(!matches("*.secret", "dir.secret/inner"));
        assert!(!pattern("*.secret").anchored);
    }

    #[test]
    fn a_trailing_slash_hides_a_directory_anywhere_in_the_workspace() {
        let secrets = pattern("secrets/");
        assert!(secrets.anchored && secrets.contents);
        assert!(matches("secrets/", "secrets"));
        assert!(matches("secrets/", "secrets/db.yml"));
        assert!(matches("secrets/", "app/secrets/db.yml"));
        assert!(!matches("secrets/", "app/mysecrets/db.yml"));
    }

    #[test]
    fn a_slash_anchors_to_the_root() {
        assert!(matches("config/prod/*.yml", "config/prod/db.yml"));
        assert!(!matches("config/prod/*.yml", "app/config/prod/db.yml"));
        assert!(!matches("config/prod/*.yml", "config/prod/sub/db.yml"));
        assert!(matches("./config/prod/", "config/prod/db.yml"));
    }

    #[test]
    fn a_double_star_spans_segments() {
        assert!(matches("config/**/*.yml", "config/db.yml"));
        assert!(matches("config/**/*.yml", "config/a/b/db.yml"));
        assert!(!matches("config/**/*.yml", "other/db.yml"));
        assert!(matches("**/local.yml", "a/b/local.yml"));
        assert!(matches("**/local.yml", "local.yml"));
        assert!(pattern("config/**").contents);
        assert!(matches("config/**", "config"));
        assert!(matches("config/**", "config/a/b"));
        assert!(!matches("config/**", "app/config/a"));
    }

    #[test]
    fn a_question_mark_is_one_character() {
        assert!(matches("key?.txt", "key1.txt"));
        assert!(!matches("key?.txt", "key12.txt"));
        assert!(!matches("a?b", "a/b"));
    }

    #[test]
    fn bad_patterns_name_the_problem() {
        for (raw, expect) in [
            ("/etc/hosts", "relative"),
            ("~/.aws", "relative"),
            ("../x", "inside"),
            ("a/../b", "inside"),
            ("[ab].txt", "not supported"),
            ("!keep", "not supported"),
            ("a**b", "whole path segment"),
            ("**", "everything"),
            ("**/", "everything"),
            ("a//b", "empty path segment"),
        ] {
            let error = HidePattern::parse(raw).unwrap_err();
            assert!(error.contains(expect), "{raw}: {error}");
        }
        assert_eq!(HidePattern::parse("   ").unwrap(), None);
    }

    #[test]
    fn seatbelt_gets_the_name_and_for_a_directory_its_children() {
        let workspace = std::path::Path::new("/work/my.app");
        assert_eq!(
            pattern("*.secret").seatbelt_regexes(workspace),
            vec![r".*/[^/]*\.[Ss][Ee][Cc][Rr][Ee][Tt]$".to_owned()]
        );
        assert_eq!(
            pattern("config/a.yml").seatbelt_regexes(workspace),
            vec![r"^/work/my\.app/[Cc][Oo][Nn][Ff][Ii][Gg]/[Aa]\.[Yy][Mm][Ll]$".to_owned()]
        );
        assert_eq!(
            pattern("keys/").seatbelt_regexes(workspace),
            vec![
                r"^/work/my\.app/([^/]+/)*[Kk][Ee][Yy][Ss]$".to_owned(),
                r"^/work/my\.app/([^/]+/)*[Kk][Ee][Yy][Ss]/".to_owned(),
            ]
        );
    }

    #[test]
    fn deny_lines_split_paths_from_patterns() {
        let parsed = parse_deny_lines(
            "*.secret\n\n  *.secret \n~/work/keys\n/etc/app.conf\n~/work/keys\napplication.properties\n",
        )
        .unwrap();
        assert_eq!(parsed.patterns.len(), 2);
        assert_eq!(
            parsed.paths,
            vec!["~/work/keys".to_owned(), "/etc/app.conf".to_owned()]
        );
    }

    #[test]
    fn a_bad_deny_line_names_the_problem() {
        for (raw, expect) in [
            ("~/x/*.key", "taken literally"),
            ("/etc/*.conf", "taken literally"),
            ("~ada/secrets", "own home directory"),
            ("/", "deny everything"),
            ("~", "deny everything"),
            ("~/", "deny everything"),
            ("../x", "inside"),
        ] {
            let error = parse_deny_lines(raw).unwrap_err();
            assert!(error.contains(expect), "{raw}: {error}");
        }
        let lenient = parse_deny_lines_lenient("ok.txt\n/etc/*.conf\n~/fine");
        assert_eq!(lenient.patterns.len(), 1);
        assert_eq!(lenient.paths, vec!["~/fine".to_owned()]);
    }

    #[test]
    fn only_a_glob_is_a_pattern_in_the_files_table() {
        assert!(is_pattern("*.secret"));
        assert!(is_pattern("config/*.yml"));
        assert!(is_pattern("**/application.properties"));
        assert!(!is_pattern("seed.sql"));
        assert!(!is_pattern("config/dev.key"));
    }
}
