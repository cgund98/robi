//! Routes for pushing a session's branch and for its change request: a pull
//! request on GitHub.
//!
//! Every route here is a button. Push and open refuse while the session runs
//! a turn, and run in their own task so a closed connection cannot stop them
//! halfway. The design is docs/src/design/workspace/change-requests.md.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};

use crate::agent::worktree::change_request::{
    ChangeRequestStatus, ChangeRequests, OpenRequest, PushOutcome,
};
use crate::domain::change_request::ChangeRequestRecord;
use crate::domain::error::ServiceError;
use crate::web_api::chat_session::parse_chat_session_id;
use crate::web_api::state::AppState;
use crate::web_api::worktree::{idle, to_completion};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/chat_sessions/{id}/change_request",
            get(change_request_status).post(open_change_request),
        )
        .route(
            "/api/v1/chat_sessions/{id}/change_request/push",
            post(push_branch),
        )
        .route(
            "/api/v1/chat_sessions/{id}/change_request/draft",
            post(draft_change_request),
        )
        .route(
            "/api/v1/chat_sessions/{id}/change_request/link",
            post(link_change_request),
        )
        .route(
            "/api/v1/chat_sessions/{id}/change_request/refresh",
            post(refresh_change_request),
        )
        .route(
            "/api/v1/chat_sessions/{id}/change_request/feedback",
            get(change_request_feedback),
        )
        .route(
            "/api/v1/chat_sessions/{id}/change_request/feedback/send",
            post(send_feedback),
        )
        .route(
            "/api/v1/chat_sessions/{id}/change_request/feedback/dismiss",
            post(dismiss_feedback),
        )
        .with_state(state)
}

fn service(state: &AppState) -> Result<Arc<ChangeRequests>, ServiceError> {
    state
        .change_requests
        .clone()
        .ok_or_else(|| ServiceError::NotFound("pull requests are not available".into()))
}

/// A stored change request.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ChangeRequestBody {
    /// `github`.
    pub forge: String,
    pub host: String,
    /// `owner/repo`.
    pub project: String,
    pub number: u64,
    pub url: String,
    pub source_branch: String,
    pub target_branch: String,
    pub title: String,
    /// `draft`, `open`, `merged`, or `closed`.
    pub state: String,
    pub last_synced_at: Option<String>,
}

impl From<ChangeRequestRecord> for ChangeRequestBody {
    fn from(record: ChangeRequestRecord) -> Self {
        Self {
            forge: record.forge,
            host: record.host,
            project: record.project,
            number: record.number,
            url: record.url,
            source_branch: record.source_branch,
            target_branch: record.target_branch,
            title: record.title,
            state: record.state.as_str().to_owned(),
            last_synced_at: record.last_synced_at.map(|time| time.to_rfc3339()),
        }
    }
}

/// The branch's place on its remote and the session's change request.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ChangeRequestStatusBody {
    pub branch: String,
    /// The remote a push goes to. Absent when the repository has none.
    pub remote: Option<String>,
    /// `github` when `gh` can reach the remote's host.
    pub forge: Option<String>,
    /// What the forge calls a change request: `pull request`.
    pub noun: String,
    pub host: Option<String>,
    pub project: Option<String>,
    /// Why the pull request actions are off. Push works without them.
    pub unavailable: Option<String>,
    /// The command that fixes `unavailable`, such as `gh auth login --hostname github.com`.
    pub unavailable_fix: Option<String>,
    /// The branch exists on the remote.
    pub pushed: bool,
    /// Local commits the remote branch does not have.
    pub ahead: usize,
    /// Changed files not committed. Push asks for a commit first.
    pub uncommitted: usize,
    pub default_target: String,
    pub draft_default: bool,
    /// The latest change request, open or not.
    pub change_request: Option<ChangeRequestBody>,
    /// New, unresolved review feedback on the open pull request, as last read
    /// by the panel or the poll. Absent until it has been read.
    pub feedback_new: Option<usize>,
}

impl From<ChangeRequestStatus> for ChangeRequestStatusBody {
    fn from(status: ChangeRequestStatus) -> Self {
        Self {
            branch: status.branch,
            remote: status.remote,
            forge: status.forge.map(|forge| forge.as_str().to_owned()),
            noun: status
                .forge
                .unwrap_or(crate::agent::forge::ForgeKind::GitHub)
                .noun()
                .to_owned(),
            host: status.project.as_ref().map(|project| project.host.clone()),
            project: status.project.map(|project| project.path),
            unavailable: status
                .unavailable
                .as_ref()
                .map(|unavailable| unavailable.reason.clone()),
            unavailable_fix: status.unavailable.and_then(|unavailable| unavailable.fix),
            pushed: status.pushed,
            ahead: status.ahead,
            uncommitted: status.uncommitted,
            default_target: status.default_target,
            draft_default: status.draft_default,
            change_request: status.record.map(ChangeRequestBody::from),
            feedback_new: status.feedback_new,
        }
    }
}

/// One piece of review feedback. The text is the reviewer's or CI's, as
/// written.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct FeedbackItemBody {
    pub id: String,
    /// `review_thread`, `comment`, `review`, or `check`.
    pub kind: String,
    pub author: String,
    /// Markdown.
    pub body: String,
    pub path: Option<String>,
    pub start_line: Option<u64>,
    pub line: Option<u64>,
    pub diff_hunk: Option<String>,
    pub resolved: bool,
    pub outdated: bool,
    /// A check's name.
    pub check_name: Option<String>,
    /// A check's conclusion: `failure`, `timed_out`, `cancelled`, ...
    pub check_status: Option<String>,
    /// The check has a CI log robi quotes when it is sent.
    pub has_log: bool,
    pub url: String,
    pub updated_at: String,
    /// `sent` or `dismissed`, when the user handled it since its last edit.
    pub disposition: Option<String>,
    /// Unresolved, not outdated, and not handled.
    pub new: bool,
}

impl From<crate::agent::worktree::feedback::FeedbackItem> for FeedbackItemBody {
    fn from(item: crate::agent::worktree::feedback::FeedbackItem) -> Self {
        let feedback = item.feedback;
        let (check_name, check_status) = match feedback.check {
            Some((name, status)) => (Some(name), Some(status)),
            None => (None, None),
        };
        Self {
            id: feedback.id,
            kind: feedback.kind.as_str().to_owned(),
            author: feedback.author,
            body: feedback.body,
            path: feedback
                .location
                .as_ref()
                .map(|location| location.path.clone()),
            start_line: feedback
                .location
                .as_ref()
                .and_then(|location| location.start_line),
            line: feedback
                .location
                .as_ref()
                .and_then(|location| location.line),
            diff_hunk: feedback.diff_hunk,
            resolved: feedback.resolved,
            outdated: feedback.outdated,
            check_name,
            check_status,
            has_log: feedback.log_job.is_some(),
            url: feedback.url,
            updated_at: feedback.updated_at,
            disposition: item
                .disposition
                .map(|disposition| disposition.as_str().to_owned()),
            new: item.new,
        }
    }
}

/// The open pull request's review feedback.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct FeedbackBody {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// Review threads by file, then comments and reviews, then checks.
    pub items: Vec<FeedbackItemBody>,
    pub new_count: usize,
}

impl From<crate::agent::worktree::feedback::FeedbackView> for FeedbackBody {
    fn from(view: crate::agent::worktree::feedback::FeedbackView) -> Self {
        Self {
            number: view.number,
            title: view.title,
            url: view.url,
            items: view.items.into_iter().map(FeedbackItemBody::from).collect(),
            new_count: view.new_count,
        }
    }
}

/// The feedback items to send or dismiss, by id.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct FeedbackIds {
    pub ids: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PushBranch {
    /// Force with `--force-with-lease --force-if-includes`. The user confirmed
    /// a force push for this one push; robi never forces on its own.
    pub force: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct PushResultBody {
    pub pushed: bool,
    /// The remote has commits the branch does not, as after a squash. Ask the
    /// user before pushing again with `force`.
    pub needs_force: bool,
    /// Git's words, when it refused.
    pub message: Option<String>,
    pub status: ChangeRequestStatusBody,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct OpenChangeRequest {
    pub title: String,
    pub body: Option<String>,
    /// The branch to merge into. Defaults to the base's branch on the remote.
    pub target: Option<String>,
    /// Defaults to `change_request_draft_default`.
    pub draft: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct LinkChangeRequest {
    /// A pull request URL, `#123`, or `123`. It must be for this branch.
    pub reference: String,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ChangeRequestDraftBody {
    pub title: String,
    pub body: String,
    pub target: String,
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/chat_sessions/{id}/change_request",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "The branch's remote, whether gh can reach its forge, and the stored pull request", body = ChangeRequestStatusBody),
        (status = 409, description = "The session has no ready worktree")
    )
)]
pub async fn change_request_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ChangeRequestStatusBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    Ok(Json(service(&state)?.status(session).await?.into()))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/change_request/push",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = PushBranch,
    responses(
        (status = 200, description = "Pushed, or refused as not a fast-forward with `needs_force`", body = PushResultBody),
        (status = 409, description = "Uncommitted changes, a turn or merge running, no remote, a refused lease, or git failed")
    )
)]
pub async fn push_branch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<PushBranch>,
) -> Result<Json<PushResultBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let requests = service(&state)?;
    let pusher = Arc::clone(&requests);
    let force = body.force.unwrap_or(false);
    let outcome = to_completion(async move { pusher.push(session, force).await }).await?;
    let status = requests.status(session).await?.into();
    Ok(Json(match outcome {
        PushOutcome::Pushed => PushResultBody {
            pushed: true,
            needs_force: false,
            message: None,
            status,
        },
        PushOutcome::NeedsForce(message) => PushResultBody {
            pushed: false,
            needs_force: true,
            message: Some(message),
            status,
        },
    }))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/change_request",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = OpenChangeRequest,
    responses(
        (status = 200, description = "Pushed if needed, then linked the branch's open pull request or opened one", body = ChangeRequestBody),
        (status = 400, description = "No title"),
        (status = 409, description = "Already open, gh not signed in, the remote is not on GitHub, the push needs force, or GitHub refused")
    )
)]
pub async fn open_change_request(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<OpenChangeRequest>,
) -> Result<Json<ChangeRequestBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let requests = service(&state)?;
    let request = OpenRequest {
        title: body.title,
        body: body.body.unwrap_or_default(),
        target: body.target,
        draft: body.draft,
    };
    let record = to_completion(async move { requests.open(session, request).await }).await?;
    Ok(Json(record.into()))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/change_request/draft",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "A suggested title and body that fill the repository's template. Nothing is sent", body = ChangeRequestDraftBody),
        (status = 409, description = "No commits beyond the base, or the model gave no draft in time")
    )
)]
pub async fn draft_change_request(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ChangeRequestDraftBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let drafter = state
        .change_request_drafter
        .as_ref()
        .ok_or_else(|| ServiceError::NotFound("pull request drafts are not available".into()))?;
    let draft = drafter.draft(session).await?;
    let target = service(&state)?.status(session).await?.default_target;
    Ok(Json(ChangeRequestDraftBody {
        title: draft.title,
        body: draft.body,
        target,
    }))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/change_request/link",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = LinkChangeRequest,
    responses(
        (status = 200, description = "Linked", body = ChangeRequestBody),
        (status = 400, description = "Not a pull request on this repository, or for another branch"),
        (status = 404, description = "No such pull request"),
        (status = 409, description = "Already open, or gh not signed in")
    )
)]
pub async fn link_change_request(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<LinkChangeRequest>,
) -> Result<Json<ChangeRequestBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let requests = service(&state)?;
    let record =
        to_completion(async move { requests.link(session, &body.reference).await }).await?;
    Ok(Json(record.into()))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/change_request/refresh",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "Asked the forge for the pull request's state, or found the branch's open one", body = ChangeRequestStatusBody),
        (status = 409, description = "The session has no ready worktree")
    )
)]
pub async fn refresh_change_request(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ChangeRequestStatusBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let requests = service(&state)?;
    let status = to_completion(async move { requests.refresh(session).await }).await?;
    Ok(Json(status.into()))
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/chat_sessions/{id}/change_request/feedback",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "The open pull request's review threads, comments, reviews, and failing checks", body = FeedbackBody),
        (status = 409, description = "No open pull request, gh cannot reach the host, or GitHub refused")
    )
)]
pub async fn change_request_feedback(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<FeedbackBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let requests = service(&state)?;
    let view = to_completion(async move { requests.feedback(session).await }).await?;
    Ok(Json(view.into()))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/change_request/feedback/send",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = FeedbackIds,
    responses(
        (status = 200, description = "Sent to the agent as one message; the items are marked sent", body = FeedbackBody),
        (status = 400, description = "No items picked"),
        (status = 409, description = "A turn is running, an item is gone, or the forge refused")
    )
)]
pub async fn send_feedback(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<FeedbackIds>,
) -> Result<Json<FeedbackBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let requests = service(&state)?;
    let reader = Arc::clone(&requests);
    let ids = body.ids;
    let (instruction, addressing) =
        to_completion(async move { reader.address_feedback(session, &ids).await }).await?;
    // Marked only once the message is accepted, so a refused send leaves the
    // items new.
    state
        .chat_message_service
        .submit_instruction(session, &instruction, Vec::new(), Vec::new())
        .await?;
    let view = requests.addressed(addressing).await?;
    Ok(Json(view.into()))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/change_request/feedback/dismiss",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = FeedbackIds,
    responses(
        (status = 200, description = "Marked dismissed; an edit on the forge makes an item new again", body = FeedbackBody),
        (status = 400, description = "No items picked"),
        (status = 409, description = "An item is gone, or the forge refused")
    )
)]
pub async fn dismiss_feedback(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<FeedbackIds>,
) -> Result<Json<FeedbackBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let requests = service(&state)?;
    let ids = body.ids;
    let view = to_completion(async move { requests.dismiss_feedback(session, &ids).await }).await?;
    Ok(Json(view.into()))
}
