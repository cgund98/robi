//! A git remote URL as a forge host and project.

use crate::agent::forge::Project;

/// `git@github.com:acme/app.git`, `ssh://git@host:22/acme/app`,
/// `https://github.com/acme/app.git`, and `https://user@host/acme/app` all read
/// as host and `owner/repo`. A local path or a URL with no project reads as
/// `None`.
pub fn parse_remote_url(url: &str) -> Option<Project> {
    let url = url.trim();
    let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(scheme, "https" | "http" | "ssh" | "git" | "git+ssh") {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        let host = host.split(':').next()?;
        (host, path)
    } else {
        // scp-like: `[user@]host:path`. A Windows drive or a local path has no
        // host before the colon.
        let (authority, path) = url.split_once(':')?;
        if authority.contains('/') || path.starts_with("//") {
            return None;
        }
        (authority.rsplit('@').next()?, path)
    };
    let path = path
        .trim_matches('/')
        .trim_end_matches(".git")
        .trim_end_matches('/');
    if host.is_empty() || path.split('/').filter(|part| !part.is_empty()).count() < 2 {
        return None;
    }
    Some(Project {
        host: host.to_ascii_lowercase(),
        path: path.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(host: &str, path: &str) -> Option<Project> {
        Some(Project {
            host: host.into(),
            path: path.into(),
        })
    }

    #[test]
    fn ssh_and_https_forms_read_the_same() {
        let expected = project("github.com", "acme/app");
        for url in [
            "git@github.com:acme/app.git",
            "git@github.com:acme/app",
            "ssh://git@github.com/acme/app.git",
            "ssh://git@github.com:22/acme/app",
            "https://github.com/acme/app.git",
            "https://github.com/acme/app/",
            "https://token@GitHub.com/acme/app",
        ] {
            assert_eq!(parse_remote_url(url), expected, "{url}");
        }
    }

    #[test]
    fn enterprise_hosts_and_nested_paths_are_kept() {
        assert_eq!(
            parse_remote_url("git@github.example.com:platform/app.git"),
            project("github.example.com", "platform/app")
        );
        assert_eq!(
            parse_remote_url("https://gitlab.com/group/sub/repo.git"),
            project("gitlab.com", "group/sub/repo")
        );
    }

    #[test]
    fn local_paths_are_not_forges() {
        assert_eq!(parse_remote_url("/srv/git/app.git"), None);
        assert_eq!(parse_remote_url("../app"), None);
        assert_eq!(parse_remote_url("file:///srv/git/app.git"), None);
        assert_eq!(parse_remote_url("https://github.com/acme"), None);
    }
}
