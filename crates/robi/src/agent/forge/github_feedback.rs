//! GitHub's review feedback, as robi's [`Feedback`].
//!
//! Review threads come from GraphQL, which alone says whether a thread is
//! resolved or outdated. Pull request comments and review bodies come from
//! REST, and so do the check runs and commit statuses on the head commit, of
//! which only the failing ones are feedback. A GitHub Actions job's log is
//! read from its `logs` URL, which redirects to storage; `reqwest` drops the
//! token on that cross-host hop.

use reqwest::Method;
use serde_json::{json, Value};

use crate::agent::forge::github::{graphql_url, GitHub};
use crate::agent::forge::{Feedback, FeedbackKind, ForgeError, Location, Project};

/// The most of a job log kept in memory: its end, where the failure is.
const LOG_KEEP_BYTES: usize = 1024 * 1024;

/// Check conclusions that are feedback. Success, neutral, and skipped are not.
const FAILING: &[&str] = &[
    "failure",
    "timed_out",
    "cancelled",
    "action_required",
    "startup_failure",
];

const THREADS_QUERY: &str = r#"
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    pullRequest(number: $number) {
      reviewThreads(first: 100) {
        nodes {
          id
          isResolved
          isOutdated
          path
          line
          startLine
          originalLine
          originalStartLine
          comments(first: 50) {
            nodes { author { login } body url updatedAt diffHunk }
          }
        }
      }
    }
  }
}
"#;

impl GitHub {
    pub(super) async fn fetch_feedback(
        &self,
        project: &Project,
        number: u64,
    ) -> Result<Vec<Feedback>, ForgeError> {
        let repo = &project.path;
        let pull = self
            .get_json(&format!("/repos/{repo}/pulls/{number}"))
            .await?;
        let head = pull
            .get("head")
            .and_then(|head| head.get("sha"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();

        let mut items = self.threads(project, number).await?;
        items.extend(parse_issue_comments(
            &self
                .get_json(&format!(
                    "/repos/{repo}/issues/{number}/comments?per_page=100"
                ))
                .await?,
        ));
        items.extend(parse_reviews(
            &self
                .get_json(&format!(
                    "/repos/{repo}/pulls/{number}/reviews?per_page=100"
                ))
                .await?,
        ));
        if !head.is_empty() {
            items.extend(parse_check_runs(
                &self
                    .get_json(&format!(
                        "/repos/{repo}/commits/{head}/check-runs?per_page=100"
                    ))
                    .await?,
            ));
            items.extend(parse_statuses(
                &self
                    .get_json(&format!("/repos/{repo}/commits/{head}/status"))
                    .await?,
            ));
        }
        Ok(items)
    }

    pub(super) async fn fetch_log(
        &self,
        project: &Project,
        job: u64,
    ) -> Result<String, ForgeError> {
        let path = format!("/repos/{}/actions/jobs/{job}/logs", project.path);
        let response = self.send(Method::GET, &path, None, None).await?;
        if !response.status().is_success() {
            return Err(match self.json(response).await {
                Err(err) => err,
                Ok(_) => ForgeError::Transport("GitHub did not return the job log".into()),
            });
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|err| ForgeError::Transport(err.without_url().to_string()))?;
        let start = bytes.len().saturating_sub(LOG_KEEP_BYTES);
        Ok(String::from_utf8_lossy(&bytes[start..]).into_owned())
    }

    async fn get_json(&self, path: &str) -> Result<Value, ForgeError> {
        let response = self.send(Method::GET, path, None, None).await?;
        self.json(response).await
    }

    async fn threads(&self, project: &Project, number: u64) -> Result<Vec<Feedback>, ForgeError> {
        let (owner, name) = project
            .path
            .split_once('/')
            .ok_or_else(|| ForgeError::Refused(format!("{} is not owner/repo", project.path)))?;
        let body = json!({
            "query": THREADS_QUERY,
            "variables": { "owner": owner, "name": name, "number": number },
        });
        let response = self
            .send_to(Method::POST, &graphql_url(&self.host), Some(&body), None)
            .await?;
        parse_threads(&self.json(response).await?)
    }
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn login(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|user| user.get("login"))
        .and_then(Value::as_str)
        .unwrap_or("ghost")
        .to_owned()
}

/// GraphQL review threads. A thread's replies follow its first comment, each
/// under its author's name.
pub fn parse_threads(body: &Value) -> Result<Vec<Feedback>, ForgeError> {
    if let Some(errors) = body.get("errors").and_then(Value::as_array) {
        let message = errors
            .iter()
            .filter_map(|error| error.get("message").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(ForgeError::Refused(format!("GitHub GraphQL: {message}")));
    }
    let nodes = body
        .pointer("/data/repository/pullRequest/reviewThreads/nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut items = Vec::new();
    for node in nodes {
        let comments = node
            .pointer("/comments/nodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let Some(first) = comments.first() else {
            continue;
        };
        let mut body = text(first, "body");
        for reply in &comments[1..] {
            body.push_str(&format!(
                "\n\nReply from {}:\n{}",
                login(reply, "author"),
                text(reply, "body")
            ));
        }
        let updated_at = comments
            .iter()
            .map(|comment| text(comment, "updatedAt"))
            .max()
            .unwrap_or_default();
        let line = |key: &str| node.get(key).and_then(Value::as_u64);
        let hunk = text(first, "diffHunk");
        items.push(Feedback {
            id: text(&node, "id"),
            kind: FeedbackKind::ReviewThread,
            author: login(first, "author"),
            body,
            location: Some(Location {
                path: text(&node, "path"),
                start_line: line("startLine").or_else(|| line("originalStartLine")),
                line: line("line").or_else(|| line("originalLine")),
            }),
            diff_hunk: (!hunk.is_empty()).then_some(hunk),
            resolved: node.get("isResolved").and_then(Value::as_bool) == Some(true),
            outdated: node.get("isOutdated").and_then(Value::as_bool) == Some(true),
            check: None,
            log_job: None,
            url: text(first, "url"),
            updated_at,
        });
    }
    Ok(items)
}

/// Comments on the pull request as a whole.
pub fn parse_issue_comments(body: &Value) -> Vec<Feedback> {
    body.as_array()
        .into_iter()
        .flatten()
        .map(|comment| Feedback {
            id: format!(
                "comment:{}",
                comment
                    .get("id")
                    .and_then(Value::as_u64)
                    .unwrap_or_default()
            ),
            kind: FeedbackKind::Comment,
            author: login(comment, "user"),
            body: text(comment, "body"),
            location: None,
            diff_hunk: None,
            resolved: false,
            outdated: false,
            check: None,
            log_job: None,
            url: text(comment, "html_url"),
            updated_at: text(comment, "updated_at"),
        })
        .collect()
}

/// Submitted reviews with something to say: a body, or a request for changes.
pub fn parse_reviews(body: &Value) -> Vec<Feedback> {
    body.as_array()
        .into_iter()
        .flatten()
        .filter_map(|review| {
            let state = text(review, "state");
            let mut words = text(review, "body");
            if state == "PENDING" || state == "DISMISSED" {
                return None;
            }
            if words.trim().is_empty() {
                if state != "CHANGES_REQUESTED" {
                    return None;
                }
                words = "Requested changes.".to_owned();
            }
            Some(Feedback {
                id: format!(
                    "review:{}",
                    review.get("id").and_then(Value::as_u64).unwrap_or_default()
                ),
                kind: FeedbackKind::Review,
                author: login(review, "user"),
                body: words,
                location: None,
                diff_hunk: None,
                resolved: false,
                outdated: false,
                check: None,
                log_job: None,
                url: text(review, "html_url"),
                updated_at: text(review, "submitted_at"),
            })
        })
        .collect()
}

/// Failing check runs. A GitHub Actions run's id is its job's, so its log can
/// be read.
pub fn parse_check_runs(body: &Value) -> Vec<Feedback> {
    body.get("check_runs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|run| {
            let conclusion = text(run, "conclusion");
            if !FAILING.contains(&conclusion.as_str()) {
                return None;
            }
            let id = run.get("id").and_then(Value::as_u64).unwrap_or_default();
            let app = run
                .get("app")
                .and_then(|app| app.get("slug"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let output = run.get("output").cloned().unwrap_or(Value::Null);
            let summary = [text(&output, "title"), text(&output, "summary")]
                .into_iter()
                .filter(|part| !part.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            Some(Feedback {
                id: format!("check:{id}"),
                kind: FeedbackKind::Check,
                author: if app.is_empty() {
                    "ci".into()
                } else {
                    app.to_owned()
                },
                body: summary,
                location: None,
                diff_hunk: None,
                resolved: false,
                outdated: false,
                check: Some((text(run, "name"), conclusion)),
                log_job: (app == "github-actions").then_some(id),
                url: text(run, "html_url"),
                updated_at: text(run, "completed_at"),
            })
        })
        .collect()
}

/// Failing commit statuses, the older API some CI services still use.
pub fn parse_statuses(body: &Value) -> Vec<Feedback> {
    body.get("statuses")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|status| {
            let state = text(status, "state");
            if state != "failure" && state != "error" {
                return None;
            }
            let context = text(status, "context");
            Some(Feedback {
                id: format!("status:{context}"),
                kind: FeedbackKind::Check,
                author: login(status, "creator"),
                body: text(status, "description"),
                location: None,
                diff_hunk: None,
                resolved: false,
                outdated: false,
                check: Some((context, state)),
                log_job: None,
                url: text(status, "target_url"),
                updated_at: text(status, "updated_at"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let text = match name {
            "threads" => include_str!("fixtures/feedback_threads.json"),
            "comments" => include_str!("fixtures/feedback_comments.json"),
            "reviews" => include_str!("fixtures/feedback_reviews.json"),
            "checks" => include_str!("fixtures/feedback_checks.json"),
            "statuses" => include_str!("fixtures/feedback_statuses.json"),
            _ => unreachable!(),
        };
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn threads_keep_location_state_and_replies() {
        let items = parse_threads(&fixture("threads")).unwrap();
        assert_eq!(items.len(), 2);
        let open = &items[0];
        assert_eq!(open.id, "PRRT_open");
        assert_eq!(open.kind, FeedbackKind::ReviewThread);
        assert_eq!(open.author, "reviewer1");
        let location = open.location.as_ref().unwrap();
        assert_eq!(location.path, "src/retry.rs");
        assert_eq!((location.start_line, location.line), (Some(40), Some(52)));
        assert!(open.body.starts_with("This backoff never caps."));
        assert!(open.body.contains("Reply from author:\nGood catch"));
        assert_eq!(open.updated_at, "2026-12-09T10:05:00Z");
        assert!(open.diff_hunk.as_deref().unwrap().starts_with("@@"));
        assert!(!open.resolved && !open.outdated);
        let done = &items[1];
        assert!(done.resolved && done.outdated);
        // An outdated thread has no current line; the original one stands in.
        assert_eq!(done.location.as_ref().unwrap().line, Some(7));
    }

    #[test]
    fn a_graphql_error_is_a_refusal() {
        let body =
            serde_json::json!({"errors": [{"message": "Could not resolve to a Repository"}]});
        assert!(
            matches!(parse_threads(&body), Err(ForgeError::Refused(message)) if message.contains("Could not resolve"))
        );
    }

    #[test]
    fn comments_and_reviews_with_something_to_say() {
        let comments = parse_issue_comments(&fixture("comments"));
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].id, "comment:9001");
        assert_eq!(comments[0].author, "reviewer2");

        let reviews = parse_reviews(&fixture("reviews"));
        // An approval with no body is not feedback; an empty request for
        // changes is; a pending review is not.
        let ids: Vec<_> = reviews.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["review:2", "review:3"]);
        assert_eq!(reviews[1].body, "Requested changes.");
    }

    #[test]
    fn only_failing_checks_and_statuses_with_actions_logs() {
        let checks = parse_check_runs(&fixture("checks"));
        assert_eq!(checks.len(), 2);
        assert_eq!(checks[0].check, Some(("clippy".into(), "failure".into())));
        assert_eq!(checks[0].log_job, Some(555));
        assert!(checks[0].body.contains("3 errors"));
        // Another app's run has no log robi can read.
        assert_eq!(checks[1].log_job, None);

        let statuses = parse_statuses(&fixture("statuses"));
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].id, "status:ci/circleci: test");
        assert_eq!(
            statuses[0].check,
            Some(("ci/circleci: test".into(), "failure".into()))
        );
    }
}
