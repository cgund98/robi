//! GitHub over its REST API, for github.com and Enterprise hosts.
//!
//! `gh` supplies the token; the calls are robi's own, over `reqwest`, so the
//! stored model is not tied to one CLI's flags. A `401` reads the token again
//! once. A `403` or `429` that says the rate limit ran out answers
//! [`ForgeError::RateLimited`] with GitHub's reset time. `get` sends the last
//! `ETag`, so a poll that finds nothing new costs no rate limit.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use reqwest::{header, Method, StatusCode};
use serde_json::{json, Value};

use crate::agent::forge::auth::GhTokens;
use crate::agent::forge::{
    ChangeRequest, ChangeRequestState, Forge, ForgeError, ForgeKind, NewChangeRequest, Project,
};

const TIMEOUT: Duration = Duration::from_secs(30);

pub struct GitHub {
    pub(super) host: String,
    pub(super) api: String,
    client: reqwest::Client,
    tokens: Arc<GhTokens>,
    /// The last answer to each `get`, by URL, with its `ETag`.
    etags: tokio::sync::Mutex<HashMap<String, (String, ChangeRequest)>>,
}

/// The GraphQL endpoint for a host.
pub fn graphql_url(host: &str) -> String {
    if host == "github.com" {
        "https://api.github.com/graphql".to_owned()
    } else {
        format!("https://{host}/api/graphql")
    }
}

/// The REST root for a host: `api.github.com` for github.com, `/api/v3` on an
/// Enterprise host.
pub fn api_root(host: &str) -> String {
    if host == "github.com" {
        "https://api.github.com".to_owned()
    } else {
        format!("https://{host}/api/v3")
    }
}

impl GitHub {
    pub fn new(host: &str, tokens: Arc<GhTokens>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .build()
            .unwrap_or_default();
        Self {
            host: host.to_owned(),
            api: api_root(host),
            client,
            tokens,
            etags: Default::default(),
        }
    }

    /// A REST call: `path` is under the host's API root.
    pub(super) async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        etag: Option<&str>,
    ) -> Result<reqwest::Response, ForgeError> {
        let url = format!("{}{path}", self.api);
        self.send_to(method, &url, body, etag).await
    }

    /// A call to a full URL on this host, such as the GraphQL endpoint.
    pub(super) async fn send_to(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
        etag: Option<&str>,
    ) -> Result<reqwest::Response, ForgeError> {
        for attempt in 0..2 {
            let token = self
                .tokens
                .token(&self.host)
                .await
                .map_err(|unavailable| ForgeError::Unauthorized(unavailable.reason))?;
            let mut request = self
                .client
                .request(method.clone(), url)
                .bearer_auth(token)
                .header(header::ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .header(header::USER_AGENT, "robi");
            if let Some(etag) = etag {
                request = request.header(header::IF_NONE_MATCH, etag);
            }
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request
                .send()
                .await
                .map_err(|err| ForgeError::Transport(err.without_url().to_string()))?;
            if response.status() == StatusCode::UNAUTHORIZED && attempt == 0 {
                // The token may have been rotated by `gh auth refresh`.
                self.tokens.forget(&self.host).await;
                continue;
            }
            return Ok(response);
        }
        Err(ForgeError::Unauthorized(format!(
            "GitHub refused the token from gh for {}",
            self.host
        )))
    }

    pub(super) async fn json(&self, response: reqwest::Response) -> Result<Value, ForgeError> {
        let status = response.status();
        let reset = rate_limit_reset(response.headers());
        let limited = response
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|value| value.to_str().ok())
            == Some("0");
        let text = response
            .text()
            .await
            .map_err(|err| ForgeError::Transport(err.without_url().to_string()))?;
        if status.is_success() {
            return serde_json::from_str(&text)
                .map_err(|err| ForgeError::Transport(format!("GitHub answered: {err}")));
        }
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        Err(error_for(status, &body, limited, reset))
    }
}

/// Map a failed answer to an error, from its status and body.
pub fn error_for(
    status: StatusCode,
    body: &Value,
    limited: bool,
    reset: Option<DateTime<Utc>>,
) -> ForgeError {
    let message = github_message(body);
    match status {
        StatusCode::UNAUTHORIZED => ForgeError::Unauthorized(message),
        StatusCode::TOO_MANY_REQUESTS => ForgeError::RateLimited { until: reset },
        StatusCode::FORBIDDEN if limited || message.contains("rate limit") => {
            ForgeError::RateLimited { until: reset }
        }
        StatusCode::NOT_FOUND => ForgeError::NotFound(message),
        _ => ForgeError::Refused(message),
    }
}

/// GitHub's `message`, with each `errors[].message` after it.
fn github_message(body: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(message) = body.get("message").and_then(Value::as_str) {
        parts.push(message.to_owned());
    }
    if let Some(errors) = body.get("errors").and_then(Value::as_array) {
        for error in errors {
            if let Some(text) = error_detail(error) {
                parts.push(text);
            }
        }
    }
    if parts.is_empty() {
        "GitHub refused the request".to_owned()
    } else {
        parts.join(": ")
    }
}

/// One entry of GitHub's `errors`. Many carry no `message`, only a field and a
/// code, such as `{"field": "base", "code": "invalid"}` for a target branch the
/// repository does not have.
fn error_detail(error: &Value) -> Option<String> {
    if let Some(message) = error.get("message").and_then(Value::as_str) {
        return Some(message.to_owned());
    }
    if let Some(text) = error.as_str() {
        return Some(text.to_owned());
    }
    let field = error.get("field").and_then(Value::as_str);
    let code = error.get("code").and_then(Value::as_str);
    let text = match (field, code) {
        (Some("base"), Some("invalid")) => {
            "the target branch does not exist on GitHub; push it or pick another".to_owned()
        }
        (Some("head"), Some("invalid")) => {
            "GitHub does not have the branch; push it first".to_owned()
        }
        (Some(field), Some("missing_field")) => format!("{field} is required"),
        (Some(field), Some("already_exists")) => format!("{field} already exists"),
        (Some(field), Some(code)) => format!("{field} is {}", code.replace('_', " ")),
        (None, Some(code)) => code.replace('_', " "),
        (Some(field), None) => format!("{field} was refused"),
        (None, None) => return None,
    };
    Some(text)
}

fn rate_limit_reset(headers: &header::HeaderMap) -> Option<DateTime<Utc>> {
    let read = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<i64>().ok())
    };
    if let Some(seconds) = read("retry-after") {
        return Some(Utc::now() + chrono::Duration::seconds(seconds));
    }
    read("x-ratelimit-reset").and_then(|epoch| Utc.timestamp_opt(epoch, 0).single())
}

/// A pull request object, as robi's type.
pub fn parse_pull(value: &Value) -> Result<ChangeRequest, ForgeError> {
    let field = |name: &str| {
        value
            .get(name)
            .ok_or_else(|| ForgeError::Transport(format!("GitHub's pull request has no {name}")))
    };
    let number = field("number")?
        .as_u64()
        .ok_or_else(|| ForgeError::Transport("the pull request number is not a number".into()))?;
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let merged = value.get("merged").and_then(Value::as_bool) == Some(true)
        || value
            .get("merged_at")
            .is_some_and(|merged| !merged.is_null());
    let state = if merged {
        ChangeRequestState::Merged
    } else if text(field("state")?) == "closed" {
        ChangeRequestState::Closed
    } else if value.get("draft").and_then(Value::as_bool) == Some(true) {
        ChangeRequestState::Draft
    } else {
        ChangeRequestState::Open
    };
    let branch = |side: &str| {
        value
            .get(side)
            .and_then(|side| side.get("ref"))
            .map(text)
            .unwrap_or_default()
    };
    Ok(ChangeRequest {
        number,
        url: text(field("html_url")?),
        state,
        source: branch("head"),
        target: branch("base"),
        title: text(field("title")?),
    })
}

#[async_trait]
impl Forge for GitHub {
    fn kind(&self) -> ForgeKind {
        ForgeKind::GitHub
    }

    async fn find_open(
        &self,
        project: &Project,
        source: &str,
    ) -> Result<Option<ChangeRequest>, ForgeError> {
        // `head` must name the owner; a branch on a fork is out of scope.
        let path = format!(
            "/repos/{}/pulls?state=open&per_page=1&head={}",
            project.path,
            url::form_urlencoded::byte_serialize(
                format!("{}:{source}", project.owner()).as_bytes()
            )
            .collect::<String>()
        );
        let response = self.send(Method::GET, &path, None, None).await?;
        let body = self.json(response).await?;
        body.as_array()
            .and_then(|pulls| pulls.first())
            .map(parse_pull)
            .transpose()
    }

    async fn create(
        &self,
        project: &Project,
        new: NewChangeRequest,
    ) -> Result<ChangeRequest, ForgeError> {
        let body = json!({
            "title": new.title,
            "body": new.body,
            "head": new.source,
            "base": new.target,
            "draft": new.draft,
        });
        let path = format!("/repos/{}/pulls", project.path);
        let response = self.send(Method::POST, &path, Some(&body), None).await?;
        parse_pull(&self.json(response).await?)
    }

    async fn get(&self, project: &Project, number: u64) -> Result<ChangeRequest, ForgeError> {
        let path = format!("/repos/{}/pulls/{number}", project.path);
        let cached = self.etags.lock().await.get(&path).cloned();
        let response = self
            .send(
                Method::GET,
                &path,
                None,
                cached.as_ref().map(|(etag, _)| etag.as_str()),
            )
            .await?;
        if response.status() == StatusCode::NOT_MODIFIED {
            if let Some((_, pull)) = cached {
                return Ok(pull);
            }
        }
        let etag = response
            .headers()
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let pull = parse_pull(&self.json(response).await?)?;
        if let Some(etag) = etag {
            self.etags.lock().await.insert(path, (etag, pull.clone()));
        }
        Ok(pull)
    }

    async fn feedback(
        &self,
        project: &Project,
        number: u64,
    ) -> Result<Vec<crate::agent::forge::Feedback>, ForgeError> {
        self.fetch_feedback(project, number).await
    }

    async fn check_log(&self, project: &Project, job: u64) -> Result<String, ForgeError> {
        self.fetch_log(project, job).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let text = match name {
            "open" => include_str!("fixtures/pull_open.json"),
            "draft" => include_str!("fixtures/pull_draft.json"),
            "merged" => include_str!("fixtures/pull_merged.json"),
            "closed" => include_str!("fixtures/pull_closed.json"),
            "exists" => include_str!("fixtures/create_exists.json"),
            _ => panic!("no fixture {name}"),
        };
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn a_pull_request_reads_as_robis_type() {
        let pull = parse_pull(&fixture("open")).unwrap();
        assert_eq!(
            pull,
            ChangeRequest {
                number: 123,
                url: "https://github.com/acme/app/pull/123".into(),
                state: ChangeRequestState::Open,
                source: "ENG-123".into(),
                target: "main".into(),
                title: "ENG-123: retry loop".into(),
            }
        );
    }

    #[test]
    fn draft_merged_and_closed_states_are_told_apart() {
        assert_eq!(
            parse_pull(&fixture("draft")).unwrap().state,
            ChangeRequestState::Draft
        );
        assert_eq!(
            parse_pull(&fixture("merged")).unwrap().state,
            ChangeRequestState::Merged
        );
        assert_eq!(
            parse_pull(&fixture("closed")).unwrap().state,
            ChangeRequestState::Closed
        );
    }

    #[test]
    fn a_refusal_carries_githubs_reasons() {
        let error = error_for(
            StatusCode::UNPROCESSABLE_ENTITY,
            &fixture("exists"),
            false,
            None,
        );
        assert_eq!(
            error,
            ForgeError::Refused(
                "Validation Failed: A pull request already exists for acme:ENG-123.".into()
            )
        );
    }

    #[test]
    fn an_exhausted_rate_limit_is_told_apart_from_a_refusal() {
        let reset = Utc.timestamp_opt(1_900_000_000, 0).single();
        let body = json!({"message": "API rate limit exceeded for user ID 1."});
        assert_eq!(
            error_for(StatusCode::FORBIDDEN, &body, true, reset),
            ForgeError::RateLimited { until: reset }
        );
        assert!(matches!(
            error_for(
                StatusCode::FORBIDDEN,
                &json!({"message": "Must have admin rights"}),
                false,
                None
            ),
            ForgeError::Refused(_)
        ));
    }

    #[test]
    fn enterprise_hosts_use_api_v3() {
        assert_eq!(api_root("github.com"), "https://api.github.com");
        assert_eq!(
            api_root("github.example.com"),
            "https://github.example.com/api/v3"
        );
    }

    #[test]
    fn a_validation_error_without_a_message_says_which_field() {
        let body = serde_json::json!({
            "message": "Validation Failed",
            "errors": [{"resource": "PullRequest", "field": "base", "code": "invalid"}]
        });
        let ForgeError::Refused(message) =
            error_for(StatusCode::UNPROCESSABLE_ENTITY, &body, false, None)
        else {
            panic!("not refused");
        };
        assert!(
            message.starts_with("Validation Failed: the target branch"),
            "{message}"
        );
    }
}
