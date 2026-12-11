//! The repository's pull request template, which the drafted body fills.
//!
//! Read from the session's tree, so a template the branch changes is the one
//! used. GitHub's places, in its order: `.github/`, the root, then `docs/`,
//! each as `pull_request_template.md` in any case, then the first file in a
//! `PULL_REQUEST_TEMPLATE/` directory there.

use std::path::Path;

/// The most of a template the drafter reads, in bytes.
pub const TEMPLATE_LIMIT: usize = 8 * 1024;

pub fn find_template(tree: &Path) -> Option<String> {
    for dir in [tree.join(".github"), tree.to_path_buf(), tree.join("docs")] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());
        if let Some(file) = entries.iter().find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("pull_request_template.md")
        }) {
            if let Some(text) = read(&file.path()) {
                return Some(text);
            }
        }
        if let Some(folder) = entries.iter().find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("pull_request_template")
                && entry.path().is_dir()
        }) {
            let Ok(files) = std::fs::read_dir(folder.path()) else {
                continue;
            };
            let mut files: Vec<_> = files
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
                })
                .collect();
            files.sort();
            if let Some(text) = files.first().and_then(|path| read(path)) {
                return Some(text);
            }
        }
    }
    None
}

fn read(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(TEMPLATE_LIMIT)]).into_owned();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "robi-template-{name}-{}",
            uuid::Uuid::now_v7().simple()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn github_dir_wins_over_the_root() {
        let root = tree("order");
        std::fs::create_dir_all(root.join(".github")).unwrap();
        std::fs::write(root.join("PULL_REQUEST_TEMPLATE.md"), "root").unwrap();
        std::fs::write(root.join(".github/pull_request_template.md"), "## What\n").unwrap();
        assert_eq!(find_template(&root).as_deref(), Some("## What"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_template_directory_gives_its_first_file() {
        let root = tree("dir");
        std::fs::create_dir_all(root.join("docs/PULL_REQUEST_TEMPLATE")).unwrap();
        std::fs::write(root.join("docs/PULL_REQUEST_TEMPLATE/b.md"), "b").unwrap();
        std::fs::write(root.join("docs/PULL_REQUEST_TEMPLATE/a.md"), "a").unwrap();
        assert_eq!(find_template(&root).as_deref(), Some("a"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_template_is_none() {
        let root = tree("none");
        assert_eq!(find_template(&root), None);
        std::fs::remove_dir_all(root).unwrap();
    }
}
