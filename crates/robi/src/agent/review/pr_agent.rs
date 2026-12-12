//! The review instructions in a repository's `.pr_agent.toml`.
//!
//! Two keys are read: `extra_instructions` under `[pr_reviewer]` and under
//! `[pr_code_suggestions]`. The rest of the file configures PR-Agent itself and
//! is ignored, so an unknown key is not an error here.

use std::path::Path;

use serde::Serialize;

use crate::agent::worktree::git;

/// The file, at the root of the repository.
pub const FILE: &str = ".pr_agent.toml";

/// Cap for one instruction value.
pub const MAX_BYTES: usize = 16 * 1024;

/// Larger than any real file. Read no more than this from the working tree.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// Which copy of the file the instructions came from.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Base,
    WorkingTree,
    #[default]
    None,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Instructions {
    /// `[pr_reviewer] extra_instructions`.
    pub review: Option<String>,
    /// `[pr_code_suggestions] extra_instructions`.
    pub suggestions: Option<String>,
    pub source: Source,
    /// What the user should know about how the file was read.
    pub warnings: Vec<String>,
}

/// Load the instructions for a review against `base`.
///
/// The base commit's copy wins, so a change cannot relax its own review. The
/// working tree's copy counts only when the base has none. `allowed` is false
/// when a path rule hides the working tree's file.
pub async fn load(root: &Path, base: &str, allowed: bool) -> Instructions {
    let mut warnings = Vec::new();
    let committed = at_commit(root, base, &mut warnings).await;
    let local = if allowed {
        let root = root.to_path_buf();
        match crate::agent::blocking::call(move || in_tree(&root)).await {
            Ok(Ok(text)) => text,
            Ok(Err(warning)) | Err(warning) => {
                warnings.push(warning);
                None
            }
        }
    } else {
        None
    };
    let (text, source) = match (committed, local) {
        (Some(committed), local) => {
            if allowed && local.as_deref() != Some(committed.as_str()) {
                warnings.push(format!(
                    "{FILE} differs from the base commit. The review used the base commit's copy."
                ));
            }
            (committed, Source::Base)
        }
        (None, Some(local)) => (local, Source::WorkingTree),
        (None, None) => {
            return Instructions {
                warnings,
                ..Instructions::default()
            }
        }
    };
    let mut parsed = parse(&text);
    if parsed.review.is_some() || parsed.suggestions.is_some() {
        parsed.source = source;
    }
    warnings.append(&mut parsed.warnings);
    parsed.warnings = warnings;
    parsed
}

async fn at_commit(root: &Path, base: &str, warnings: &mut Vec<String>) -> Option<String> {
    let entry = git::run(root, &["ls-tree", base, "--", FILE]).await.ok()?;
    if entry.trim().is_empty() {
        return None;
    }
    if entry.starts_with("120000") {
        warnings.push(format!(
            "{FILE} is a symlink in the base commit, so it was not read."
        ));
        return None;
    }
    git::run(root, &["show", &format!("{base}:{FILE}")])
        .await
        .ok()
}

fn in_tree(root: &Path) -> Result<Option<String>, String> {
    let path = root.join(FILE);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Err(format!("{FILE} is not a regular file, so it was not read."));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!("{FILE} is too large, so it was not read."));
    }
    std::fs::read_to_string(&path)
        .map(Some)
        .map_err(|err| format!("{FILE} could not be read: {err}"))
}

/// The two values, and a warning for anything that stopped one being used.
pub fn parse(text: &str) -> Instructions {
    let mut out = Instructions::default();
    let table: toml::Table = match text.parse() {
        Ok(table) => table,
        Err(err) => {
            // The message only: the rest quotes the file.
            out.warnings.push(format!(
                "{FILE} is not valid TOML, so its instructions were skipped: {}",
                err.message()
            ));
            return out;
        }
    };
    out.review = value(&table, "pr_reviewer", &mut out.warnings);
    out.suggestions = value(&table, "pr_code_suggestions", &mut out.warnings);
    out
}

fn value(table: &toml::Table, section: &str, warnings: &mut Vec<String>) -> Option<String> {
    let name = format!("[{section}] extra_instructions in {FILE}");
    let section = match table.get(section)? {
        toml::Value::Table(section) => section,
        _ => {
            warnings.push(format!(
                "[{section}] in {FILE} is not a table, so it was skipped."
            ));
            return None;
        }
    };
    let text = match section.get("extra_instructions")? {
        toml::Value::String(text) => text.trim(),
        _ => {
            warnings.push(format!("{name} is not a string, so it was skipped."));
            return None;
        }
    };
    if text.is_empty() {
        return None;
    }
    if text.len() > MAX_BYTES {
        warnings.push(format!(
            "{name} is over 16 KiB, so only the start was used."
        ));
    }
    Some(super::head(text, MAX_BYTES).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_review_sections_are_read_and_the_rest_is_ignored() {
        let parsed = parse(
            "[config]\nmodel = \"x\"\n[pr_reviewer]\nextra_instructions = \"\"\"\\\nCheck locks.\n\"\"\"\nnum_max_findings = 3\n[pr_description]\nextra_instructions = \"Use emoji.\"\n[pr_code_suggestions]\nextra_instructions = 'Prefer iterators.'\n",
        );
        assert_eq!(parsed.review.as_deref(), Some("Check locks."));
        assert_eq!(parsed.suggestions.as_deref(), Some("Prefer iterators."));
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    }

    #[test]
    fn a_file_that_cannot_be_used_says_why() {
        let broken = parse("[pr_reviewer\n");
        assert_eq!(broken.review, None);
        assert!(broken.warnings[0].contains("not valid TOML"));

        let wrong = parse("[pr_reviewer]\nextra_instructions = [\"a\"]\n");
        assert_eq!(wrong.review, None);
        assert!(wrong.warnings[0].contains("not a string"));

        let long = parse(&format!(
            "[pr_reviewer]\nextra_instructions = \"{}\"\n",
            "é".repeat(MAX_BYTES)
        ));
        assert!(long.review.unwrap().len() <= MAX_BYTES);
        assert!(long.warnings[0].contains("16 KiB"));
    }
}
