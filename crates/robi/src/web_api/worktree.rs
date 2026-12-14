//! Routes for what happens to a worktree after it is made: the workspace list,
//! removal that keeps the chat, leftover directories, and merging.
//!
//! The setup routes (`GET`/`POST /chat_sessions/{id}/worktree`) stay in
//! `chat_session.rs`. Everything here refuses while this process runs a turn
//! on the session or builds its tree, and every step that changes a tree or a
//! branch runs in its own task, so a closed connection cannot stop it halfway.
//! Removal also answers before it is done: it is a background job.

use std::sync::Arc;

use axum::{
    extract::{Path, Query, State},
    routing::{delete, get, post},
    Json, Router,
};
use robi_core::ids::SessionId;
use serde::{Deserialize, Serialize};

use crate::agent::worktree::history::{
    CommitOutcome, CommitRequest, DraftKind, HistoryPreview, Hooks, SquashRequest,
};
use crate::agent::worktree::merge::{
    Ask, MergeOptions, MergePreview, MergeStatus, Side, StartPoint,
};
use crate::agent::worktree::{Orphan, WorktreeEntry, WorktreeList, Worktrees};
use crate::domain::chat_session::model::MergeStrategy;
use crate::domain::error::ServiceError;
use crate::web_api::chat_session::{
    parse_chat_session_id, JobAccepted, WorktreeBody, WorktreeDetail,
};
use crate::web_api::state::AppState;
use crate::web_api::workspace::parse_workspace_id;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/workspaces/{id}/worktrees", get(list_worktrees))
        .route(
            "/api/v1/workspaces/{id}/worktrees/orphans/{name}",
            delete(remove_orphan),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/remove",
            post(remove_worktree),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/commit",
            get(preview_commit).post(commit_worktree),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/commit/draft",
            post(draft_commit_message),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/commit/ask",
            post(ask_agent_to_fix_hooks),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/squash",
            post(squash_worktree),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/squash/undo",
            post(undo_squash),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/sync",
            post(sync_worktree),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/base",
            post(change_worktree_base),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/branch",
            post(rename_worktree_branch),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/merge",
            get(preview_merge).post(start_merge),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/merge/continue",
            post(continue_merge),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/merge/abort",
            post(abort_merge),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/merge/side",
            post(take_side),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree/merge/ask",
            post(ask_agent),
        )
        .with_state(state)
}

pub(crate) fn harness(state: &AppState) -> Result<&Arc<Worktrees>, ServiceError> {
    state
        .worktrees
        .as_ref()
        .ok_or_else(|| ServiceError::NotFound("worktrees are not available".into()))
}

/// Run a step that changes a tree or a branch to its end, even if the client
/// goes away.
///
/// Axum drops a handler's future when the connection closes, and a page reload
/// closes it. A merge dropped between landing and recording that it landed
/// leaves the branch moved and the tree gone while the row still says `ready`
/// with the merge stored. A spawned task is not dropped with the request; the
/// response still waits for it.
pub(crate) async fn to_completion<T, F>(step: F) -> Result<T, ServiceError>
where
    F: std::future::Future<Output = Result<T, ServiceError>> + Send + 'static,
    T: Send + 'static,
{
    tokio::spawn(step).await.map_err(|err| {
        tracing::error!(%err, "a worktree step panicked");
        ServiceError::Unknown
    })?
}

/// Refuse while this process runs a turn on the session or builds its tree.
pub(crate) async fn idle(state: &AppState, session: SessionId) -> Result<(), ServiceError> {
    if state.chat_message_service.runtime.is_busy(session).await {
        return Err(ServiceError::Conflict(
            "the session is running a turn or setting up its worktree. Stop it or wait, then try again".into(),
        ));
    }
    Ok(())
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/workspaces/{id}/worktrees",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 200, description = "Every session worktree in the workspace and the leftover directories", body = WorktreeListBody),
        (status = 404, description = "Workspace not found")
    )
)]
pub async fn list_worktrees(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<WorktreeListBody>, ServiceError> {
    let workspace = parse_workspace_id(&id)?;
    let list = harness(&state)?.list(workspace).await?;
    Ok(Json(WorktreeListBody::from(list)))
}

#[axum::debug_handler]
#[utoipa::path(
    delete,
    path = "/api/v1/workspaces/{id}/worktrees/orphans/{name}",
    params(
        ("id" = String, Path, description = "Workspace id"),
        ("name" = String, Path, description = "The directory's name under .robi/worktrees")
    ),
    responses(
        (status = 204, description = "The directory and git's record of it are gone"),
        (status = 400, description = "Not a single directory name"),
        (status = 404, description = "No leftover directory of that name")
    )
)]
pub async fn remove_orphan(
    State(state): State<AppState>,
    Path((id, name)): Path<(String, String)>,
) -> Result<axum::http::StatusCode, ServiceError> {
    let workspace = parse_workspace_id(&id)?;
    let worktrees = Arc::clone(harness(&state)?);
    let removed = name.clone();
    to_completion(async move { worktrees.remove_orphan(workspace, &removed).await }).await?;
    tracing::info!(%workspace, %name, "leftover worktree removed");
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/remove",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 202, description = "The removal has started; the chat and branch are kept. The session's worktree reads `removing` until it is done", body = JobAccepted),
        (status = 409, description = "A turn, a setup, a merge, or a delete is running")
    )
)]
pub async fn remove_worktree(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(axum::http::StatusCode, Json<JobAccepted>), ServiceError> {
    let session = parse_chat_session_id(&id)?;
    state.jobs.remove(session).await?;
    Ok((
        axum::http::StatusCode::ACCEPTED,
        Json(JobAccepted::new(session, "remove")),
    ))
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/chat_sessions/{id}/worktree/commit",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "What the commit and squash dialogs show", body = CommitPreviewBody),
        (status = 409, description = "The tree is not ready")
    )
)]
pub async fn preview_commit(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<CommitPreviewBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let preview = harness(&state)?.history_preview(session).await?;
    Ok(Json(CommitPreviewBody::from(preview)))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/commit",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = CommitWorktree,
    responses(
        (status = 200, description = "Committed, or stopped for hook approval or a refusal", body = CommitResultBody),
        (status = 400, description = "No message, or a path with no change"),
        (status = 409, description = "A turn, merge, or sync is running, or there is nothing to commit")
    )
)]
pub async fn commit_worktree(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<CommitWorktree>,
) -> Result<Json<CommitResultBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let request = CommitRequest {
        message: body.message,
        paths: body.paths,
        amend: body.amend,
        hooks: parse_hooks(body.hooks.as_deref())?,
        approve_hooks: body.approve_hooks.unwrap_or(false),
    };
    let worktrees = Arc::clone(harness(&state)?);
    let committer = Arc::clone(&worktrees);
    let outcome =
        to_completion(async move { committer.commit_changes(session, request).await }).await?;
    CommitResultBody::new(outcome, &worktrees, session).await
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/commit/draft",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = DraftCommitMessage,
    responses(
        (status = 200, description = "A suggested message. Nothing is written to the chat", body = CommitDraftBody),
        (status = 409, description = "Nothing to describe, or the model gave no draft in time")
    )
)]
pub async fn draft_commit_message(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<DraftCommitMessage>,
) -> Result<Json<CommitDraftBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let drafter = state
        .commit_drafter
        .as_ref()
        .ok_or_else(|| ServiceError::NotFound("commit drafts are not available".into()))?;
    let kind = match body.kind.as_deref().unwrap_or("commit") {
        "commit" => DraftKind::Commit {
            paths: body.paths,
            amend: body.amend,
        },
        "squash" => DraftKind::Squash {
            include_uncommitted: body.include_uncommitted.unwrap_or(false),
        },
        other => {
            return Err(ServiceError::BadRequest(format!(
                "unknown draft kind: {other}. Use commit or squash"
            )))
        }
    };
    let message = drafter.draft(session, kind).await?;
    Ok(Json(CommitDraftBody { message }))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/commit/ask",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 202, description = "The hook output was sent to the session as a user message"),
        (status = 409, description = "No hook has failed, or a turn is running")
    )
)]
pub async fn ask_agent_to_fix_hooks(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<axum::http::StatusCode, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let instruction = harness(&state)?.hook_instruction(session)?;
    state
        .chat_message_service
        .runtime
        .submit(session, instruction, Vec::new(), Vec::new())
        .await?;
    Ok(axum::http::StatusCode::ACCEPTED)
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/squash",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = SquashWorktree,
    responses(
        (status = 200, description = "Squashed, or stopped for hook approval or a refusal", body = CommitResultBody),
        (status = 409, description = "Fewer than two commits, or a turn, merge, or sync is running")
    )
)]
pub async fn squash_worktree(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<SquashWorktree>,
) -> Result<Json<CommitResultBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let request = SquashRequest {
        message: body.message,
        include_uncommitted: body.include_uncommitted.unwrap_or(false),
        hooks: parse_hooks(body.hooks.as_deref().or(Some("run")))?,
        approve_hooks: body.approve_hooks.unwrap_or(false),
    };
    let worktrees = Arc::clone(harness(&state)?);
    let squasher = Arc::clone(&worktrees);
    let outcome = to_completion(async move { squasher.squash(session, request).await }).await?;
    CommitResultBody::new(outcome, &worktrees, session).await
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/squash/undo",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "The branch is back on its tip from before the squash", body = WorktreeDetail),
        (status = 409, description = "Nothing to undo, or the branch has moved since")
    )
)]
pub async fn undo_squash(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<WorktreeDetail>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let worktrees = Arc::clone(harness(&state)?);
    let undoer = Arc::clone(&worktrees);
    to_completion(async move { undoer.undo_squash(session).await }).await?;
    Ok(Json(WorktreeDetail::from(worktrees.detail(session).await?)))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/sync",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "Synced, or stopped on a conflict like a merge", body = MergeStatusBody),
        (status = 409, description = "Uncommitted changes, a merge already running, or the fetch failed")
    )
)]
pub async fn sync_worktree(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<MergeStatusBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let worktrees = Arc::clone(harness(&state)?);
    let status = to_completion(async move { worktrees.sync_start(session).await }).await?;
    Ok(Json(MergeStatusBody::from(status)))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/base",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = ChangeBase,
    responses(
        (status = 200, description = "Rebased onto the new base, or stopped on a conflict like a merge", body = MergeStatusBody),
        (status = 400, description = "An empty base"),
        (status = 409, description = "Not a branch here, uncommitted changes, a merge already running, or the fetch failed")
    )
)]
pub async fn change_worktree_base(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ChangeBase>,
) -> Result<Json<MergeStatusBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let worktrees = Arc::clone(harness(&state)?);
    let status =
        to_completion(async move { worktrees.sync_onto(session, Some(body.base)).await }).await?;
    Ok(Json(MergeStatusBody::from(status)))
}

/// `run` or `skip`. Absent means `skip`, the merge dialog's quick commit.
fn parse_hooks(value: Option<&str>) -> Result<Hooks, ServiceError> {
    match value {
        None => Ok(Hooks::Skip),
        Some(value) => Hooks::parse(value).map_err(ServiceError::BadRequest),
    }
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/branch",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = RenameBranch,
    responses(
        (status = 200, description = "The branch was renamed", body = WorktreeDetail),
        (status = 400, description = "The name is not a valid branch name, or does not match the branch pattern"),
        (status = 409, description = "The tree is not ready, a turn or merge is running, the branch was pushed or existed before the session, or the name is taken")
    )
)]
pub async fn rename_worktree_branch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<RenameBranch>,
) -> Result<Json<WorktreeDetail>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let worktrees = Arc::clone(harness(&state)?);
    let detail =
        to_completion(async move { worktrees.rename_branch_to(session, &body.name).await }).await?;
    Ok(Json(WorktreeDetail::from(detail)))
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/chat_sessions/{id}/worktree/merge",
    params(
        ("id" = String, Path, description = "Chat session id"),
        PreviewQuery
    ),
    responses(
        (status = 200, description = "What merging into the target would do", body = MergePreviewBody),
        (status = 409, description = "The session has no ready worktree")
    )
)]
pub async fn preview_merge(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<PreviewQuery>,
) -> Result<Json<MergePreviewBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let from = match query.from.as_deref() {
        Some(from) => StartPoint::parse(from).map_err(ServiceError::BadRequest)?,
        None => StartPoint::default(),
    };
    let preview = harness(&state)?
        .merge_preview(session, query.target.as_deref(), from)
        .await?;
    Ok(Json(MergePreviewBody::from(preview)))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/merge",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = StartMerge,
    responses(
        (status = 200, description = "How far the merge got", body = MergeStatusBody),
        (status = 400, description = "Unknown strategy or start point"),
        (status = 409, description = "The merge cannot start: a refused target, uncommitted work, a running turn")
    )
)]
pub async fn start_merge(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<StartMerge>,
) -> Result<Json<MergeStatusBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let strategy = match body.strategy.as_deref() {
        Some(strategy) => MergeStrategy::parse(strategy).map_err(ServiceError::BadRequest)?,
        None => harness(&state)?.default_strategy().await,
    };
    let from = match body.from.as_deref() {
        Some(from) => StartPoint::parse(from).map_err(ServiceError::BadRequest)?,
        None => StartPoint::default(),
    };
    let worktrees = Arc::clone(harness(&state)?);
    let status = to_completion(async move {
        worktrees
            .merge_start(
                session,
                MergeOptions {
                    target: body.target,
                    from,
                    strategy,
                    message: body.message,
                    remove: body.remove.unwrap_or(true),
                },
            )
            .await
    })
    .await?;
    Ok(Json(MergeStatusBody::from(status)))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/merge/continue",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = ContinueMerge,
    responses(
        (status = 200, description = "How far the merge got", body = MergeStatusBody),
        (status = 409, description = "No merge is running, or a turn is")
    )
)]
pub async fn continue_merge(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ContinueMerge>,
) -> Result<Json<MergeStatusBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let worktrees = Arc::clone(harness(&state)?);
    let land_anyway = body.land_anyway.unwrap_or(false);
    let status =
        to_completion(async move { worktrees.merge_continue(session, land_anyway).await }).await?;
    Ok(Json(MergeStatusBody::from(status)))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/merge/abort",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "The tree is back as it was; nothing landed", body = MergeStatusBody),
        (status = 409, description = "A turn is running")
    )
)]
pub async fn abort_merge(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<MergeStatusBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let worktrees = Arc::clone(harness(&state)?);
    let status = to_completion(async move { worktrees.merge_abort(session).await }).await?;
    Ok(Json(MergeStatusBody::from(status)))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/merge/side",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = TakeSide,
    responses(
        (status = 200, description = "The file now holds one side whole", body = MergeStatusBody),
        (status = 400, description = "Unknown side, or the file is not in conflict")
    )
)]
pub async fn take_side(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<TakeSide>,
) -> Result<Json<MergeStatusBody>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let side = Side::parse(&body.side).map_err(ServiceError::BadRequest)?;
    let worktrees = Arc::clone(harness(&state)?);
    let status =
        to_completion(async move { worktrees.merge_take_side(session, &body.path, side).await })
            .await?;
    Ok(Json(MergeStatusBody::from(status)))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree/merge/ask",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = AskAgent,
    responses(
        (status = 202, description = "The instruction was sent to the session as a user message"),
        (status = 400, description = "Unknown request"),
        (status = 409, description = "Nothing to resolve or fix, or a turn is running")
    )
)]
pub async fn ask_agent(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<AskAgent>,
) -> Result<axum::http::StatusCode, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    idle(&state, session).await?;
    let ask = Ask::parse(&body.ask).map_err(ServiceError::BadRequest)?;
    let instruction = harness(&state)?.merge_instruction(session, ask).await?;
    state
        .chat_message_service
        .runtime
        .submit(session, instruction, Vec::new(), Vec::new())
        .await?;
    Ok(axum::http::StatusCode::ACCEPTED)
}

/// Every worktree in a workspace.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct WorktreeListBody {
    /// The workspace can hold worktrees: it is a git repository, or it already
    /// has trees or leftovers from them.
    pub enabled: bool,
    /// `worktree_max_per_workspace`.
    pub max: u32,
    /// Trees that count against `max`.
    pub used: usize,
    /// `worktree_idle_days`. `0` means idle trees are kept.
    pub idle_days: u32,
    /// The branch the main checkout has checked out. Null when detached.
    pub host_branch: Option<String>,
    pub worktrees: Vec<WorktreeEntryBody>,
    pub orphans: Vec<OrphanBody>,
}

/// One session's worktree in the list.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct WorktreeEntryBody {
    pub session_id: String,
    pub title: Option<String>,
    pub worktree: WorktreeBody,
    /// RFC 3339.
    pub last_used_at: String,
    /// The latest of `last_used_at` and the tree's own commits and staging. RFC 3339.
    pub last_active_at: String,
    /// The directory exists and is a git worktree.
    pub on_disk: bool,
    /// Uncommitted paths. Null when unknown or off disk.
    pub uncommitted: Option<usize>,
    /// Commits on the branch beyond its base. Null when unknown.
    pub commits: Option<usize>,
    /// Commits the host branch has that this branch does not. Null when unknown.
    pub behind: Option<usize>,
    /// `merge`, `rebase`, or `cherry_pick` when git is mid-operation in the tree.
    pub in_progress: Option<String>,
    /// When the idle job removes the tree, RFC 3339. Null when it never will.
    pub prune_at: Option<String>,
}

/// A directory under `.robi/worktrees` that no session's tree accounts for.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct OrphanBody {
    pub name: String,
    pub path: String,
    /// Git still lists it as a worktree.
    pub registered: bool,
    /// Only git's record is left; the directory is gone.
    pub missing: bool,
}

/// What to commit.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CommitWorktree {
    pub message: String,
    /// The paths to commit, relative to the tree. Absent commits every change.
    pub paths: Option<Vec<String>>,
    /// Fold into the branch's last commit. Absent lets the commit style
    /// decide: `single` folds once the branch has a commit, `stack` never does.
    pub amend: Option<bool>,
    /// `run` or `skip` the repository's commit hooks. Absent means `skip`.
    pub hooks: Option<String>,
    /// Approve the current hook files before running them.
    pub approve_hooks: Option<bool>,
}

/// Which message to draft.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct DraftCommitMessage {
    /// `commit` (default) or `squash`.
    pub kind: Option<String>,
    /// For `commit`: the paths it would take. Absent means every change.
    pub paths: Option<Vec<String>>,
    /// For `commit`: as in the commit request.
    pub amend: Option<bool>,
    /// For `squash`: whether the uncommitted changes fold in too.
    pub include_uncommitted: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CommitDraftBody {
    pub message: String,
}

/// What to squash.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SquashWorktree {
    pub message: String,
    /// Fold the uncommitted changes into the commit too. Default `false`.
    pub include_uncommitted: Option<bool>,
    /// `run` (default) or `skip` the repository's commit hooks.
    pub hooks: Option<String>,
    pub approve_hooks: Option<bool>,
}

/// One uncommitted path.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ChangedFileBody {
    pub path: String,
    /// `modified`, `added`, `deleted`, `renamed`, or `untracked`.
    pub status: String,
}

/// One commit on the branch.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct BranchCommitBody {
    pub sha: String,
    pub subject: String,
}

/// What the commit and squash dialogs show.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CommitPreviewBody {
    pub branch: String,
    pub files: Vec<ChangedFileBody>,
    pub insertions: usize,
    pub deletions: usize,
    /// `single` or `stack`.
    pub commit_style: String,
    /// The branch's commits beyond its base, oldest first.
    pub commits: Vec<BranchCommitBody>,
    /// The last commit's message, when the branch has a commit.
    pub head_message: Option<String>,
    /// The oldest commit's full message, for a squash that keeps it. Null when
    /// the branch has no commit or that message is empty.
    pub first_message: Option<String>,
    /// The hook files a commit runs, such as `pre-commit`.
    pub hooks: Vec<String>,
    pub hooks_approved: bool,
    pub undo_available: bool,
    /// Why nothing can be committed right now.
    pub blocked: Option<String>,
}

impl From<HistoryPreview> for CommitPreviewBody {
    fn from(preview: HistoryPreview) -> Self {
        Self {
            branch: preview.branch,
            files: preview
                .files
                .into_iter()
                .map(|file| ChangedFileBody {
                    path: file.path,
                    status: file.status.to_owned(),
                })
                .collect(),
            insertions: preview.insertions,
            deletions: preview.deletions,
            commit_style: preview.style.as_str().to_owned(),
            commits: preview
                .commits
                .into_iter()
                .map(|commit| BranchCommitBody {
                    sha: commit.sha,
                    subject: commit.subject,
                })
                .collect(),
            head_message: preview.head_message,
            first_message: preview.first_message,
            hooks: preview.hooks,
            hooks_approved: preview.hooks_approved,
            undo_available: preview.undo,
            blocked: preview.blocked,
        }
    }
}

/// How a commit or squash ended.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CommitResultBody {
    /// `committed`, `hooks_need_approval`, or `refused`.
    pub status: String,
    /// For `committed`: the new commit.
    pub commit: Option<String>,
    /// For `hooks_need_approval`: the hook files to approve.
    pub hooks: Vec<String>,
    /// For `refused`: git's or the hook's output.
    pub output: Option<String>,
    pub worktree: WorktreeDetail,
}

impl CommitResultBody {
    async fn new(
        outcome: CommitOutcome,
        worktrees: &Worktrees,
        session: SessionId,
    ) -> Result<Json<Self>, ServiceError> {
        let worktree = WorktreeDetail::from(worktrees.detail(session).await?);
        let body = match outcome {
            CommitOutcome::Committed { commit } => Self {
                status: "committed".into(),
                commit: Some(commit),
                hooks: Vec::new(),
                output: None,
                worktree,
            },
            CommitOutcome::HooksNeedApproval { hooks } => Self {
                status: "hooks_need_approval".into(),
                commit: None,
                hooks,
                output: None,
                worktree,
            },
            CommitOutcome::Refused { output } => Self {
                status: "refused".into(),
                commit: None,
                hooks: Vec::new(),
                output: Some(output),
                worktree,
            },
        };
        Ok(Json(body))
    }
}

/// A new base for the session's branch: a local branch such as `main`, or a
/// remote one such as `origin/main`.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ChangeBase {
    pub base: String,
}

/// A new name for the session's branch, used as typed.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RenameBranch {
    pub name: String,
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub struct PreviewQuery {
    /// The branch to merge into. Default: the branch the main checkout has
    /// checked out.
    pub target: Option<String>,
    /// For a new branch: `host` (default) or `base`.
    pub from: Option<String>,
}

/// The merge dialog's choices.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct StartMerge {
    /// The local branch to land on. Default: the one the main checkout has
    /// checked out. A name that does not exist is created at landing.
    pub target: Option<String>,
    /// For a new target: `host` (default) or `base`.
    pub from: Option<String>,
    /// `merge`, `squash`, or `rebase`. Default: `worktree_merge_strategy`,
    /// which is `rebase` unless changed.
    pub strategy: Option<String>,
    /// The commit message. Default: the session title.
    pub message: Option<String>,
    /// Remove the tree once the merge lands. Default `true`.
    pub remove: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ContinueMerge {
    /// Land even though `[worktrees.merge] check` failed.
    pub land_anyway: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TakeSide {
    /// The conflicting path, relative to the tree.
    pub path: String,
    /// `session` or `target`.
    pub side: String,
}

#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AskAgent {
    /// `resolve` (conflict markers) or `fix` (a failed merge check).
    pub ask: String,
}

/// Where a merge stands.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MergeStatusBody {
    /// `idle`, `conflicted`, `check_failed`, `host_blocked`, `integrated`,
    /// `synced`, or `merged`. For `synced`, `target` is the base the branch
    /// now sits on.
    pub status: String,
    /// Conflicting paths, or the host's uncommitted paths that block landing.
    pub files: Vec<String>,
    /// Why a check failed or the host refused.
    pub message: Option<String>,
    /// For a rebase that stopped: the commit it stopped on and the count.
    pub rebase_step: Option<usize>,
    pub rebase_total: Option<usize>,
    /// For `merged`: the target branch and the commit it now points at.
    pub target: Option<String>,
    pub commit: Option<String>,
    /// For `merged`: the command to push the target, when it has no upstream.
    pub push_command: Option<String>,
    /// For `merged`: whether the tree was removed.
    pub removed: Option<bool>,
    /// For `synced`: the branch already had the base's tip, so nothing moved.
    pub already: Option<bool>,
}

impl From<MergeStatus> for MergeStatusBody {
    fn from(status: MergeStatus) -> Self {
        let mut body = Self {
            status: status.as_str().to_owned(),
            files: Vec::new(),
            message: None,
            rebase_step: None,
            rebase_total: None,
            target: None,
            commit: None,
            push_command: None,
            removed: None,
            already: None,
        };
        match status {
            MergeStatus::Idle | MergeStatus::Integrated => {}
            MergeStatus::Conflicted { files, rebase } => {
                body.files = files;
                if let Some((step, total)) = rebase {
                    body.rebase_step = Some(step);
                    body.rebase_total = Some(total);
                }
            }
            MergeStatus::CheckFailed { message } => body.message = Some(message),
            MergeStatus::HostBlocked { message, files } => {
                body.message = Some(message);
                body.files = files;
            }
            MergeStatus::Synced {
                onto,
                commit,
                already,
            } => {
                body.target = Some(onto);
                body.commit = Some(commit);
                body.already = Some(already);
            }
            MergeStatus::Merged {
                target,
                commit,
                push,
                removed,
            } => {
                body.target = Some(target);
                body.commit = Some(commit);
                body.push_command = push;
                body.removed = Some(removed);
            }
        }
        body
    }
}

/// One local branch for the target picker.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MergeBranchBody {
    pub name: String,
    /// Where it is checked out, if anywhere.
    pub checked_out_at: Option<String>,
    /// The main checkout has it checked out.
    pub is_host: bool,
}

/// What merging into a target would do.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct MergePreviewBody {
    /// Why merging cannot run on this machine, such as a git older than 2.38.
    pub unavailable: Option<String>,
    pub session_branch: String,
    pub host_branch: Option<String>,
    /// The resolved target. Empty when the main checkout is detached and none
    /// was named.
    pub target: String,
    /// `host`, `existing`, `new`, or `refused`.
    pub target_status: String,
    /// Why the target is refused.
    pub target_refusal: Option<String>,
    pub checked_out_at: Option<String>,
    /// For a new target: where it starts.
    pub from_label: Option<String>,
    /// The session's own start, for the **Start from** choice.
    pub base_label: String,
    pub branches: Vec<MergeBranchBody>,
    pub conflicts: Vec<String>,
    pub files: usize,
    pub commits: usize,
    pub tree_dirty: Vec<String>,
    pub host_dirty: Vec<String>,
    /// `merge`, `squash`, or `rebase`: the stored merge's, else the setting.
    pub strategy: String,
    pub message: String,
    /// The workspace has a `[worktrees.merge] check`.
    pub has_check: bool,
    /// The merge already running in the session, if any.
    pub merge: MergeStatusBody,
}

impl From<MergePreview> for MergePreviewBody {
    fn from(preview: MergePreview) -> Self {
        let target_refusal = match &preview.target_status {
            crate::agent::worktree::merge::TargetStatus::Refused(reason) => Some(reason.clone()),
            _ => None,
        };
        Self {
            unavailable: preview.unavailable,
            session_branch: preview.session_branch,
            host_branch: preview.host_branch,
            target: preview.target,
            target_status: preview.target_status.as_str().to_owned(),
            target_refusal,
            checked_out_at: preview.checked_out_at,
            from_label: preview.from_label,
            base_label: preview.base_label,
            branches: preview
                .branches
                .into_iter()
                .map(|branch| MergeBranchBody {
                    name: branch.name,
                    checked_out_at: branch.checked_out_at,
                    is_host: branch.is_host,
                })
                .collect(),
            conflicts: preview.conflicts,
            files: preview.files,
            commits: preview.commits,
            tree_dirty: preview.tree_dirty,
            host_dirty: preview.host_dirty,
            strategy: preview.strategy.as_str().to_owned(),
            message: preview.message,
            has_check: preview.has_check,
            merge: MergeStatusBody::from(preview.status),
        }
    }
}

impl From<WorktreeList> for WorktreeListBody {
    fn from(list: WorktreeList) -> Self {
        Self {
            enabled: list.enabled,
            max: list.max,
            used: list.used,
            idle_days: list.idle_days,
            host_branch: list.host_branch,
            worktrees: list
                .entries
                .into_iter()
                .map(WorktreeEntryBody::from)
                .collect(),
            orphans: list.orphans.into_iter().map(OrphanBody::from).collect(),
        }
    }
}

impl From<WorktreeEntry> for WorktreeEntryBody {
    fn from(entry: WorktreeEntry) -> Self {
        Self {
            session_id: entry.session.to_string(),
            title: entry.title,
            worktree: WorktreeBody::from(entry.worktree),
            last_used_at: entry.last_used_at.to_rfc3339(),
            last_active_at: entry.last_active_at.to_rfc3339(),
            on_disk: entry.on_disk,
            uncommitted: entry.uncommitted,
            commits: entry.commits,
            behind: entry.behind,
            in_progress: entry.in_progress.map(str::to_owned),
            prune_at: entry.prune_at.map(|time| time.to_rfc3339()),
        }
    }
}

impl From<Orphan> for OrphanBody {
    fn from(orphan: Orphan) -> Self {
        Self {
            name: orphan.name,
            path: orphan.path,
            registered: orphan.registered,
            missing: orphan.missing,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use super::to_completion;

    #[tokio::test]
    async fn a_step_runs_to_the_end_when_the_request_is_dropped() {
        let finished = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&finished);
        let request = to_completion(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            flag.store(true, Ordering::SeqCst);
            Ok::<_, crate::domain::error::ServiceError>(())
        });
        // The client goes away before the step is done: the handler's future is
        // dropped here, as Axum drops it on a closed connection.
        assert!(tokio::time::timeout(Duration::from_millis(5), request)
            .await
            .is_err());
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            finished.load(Ordering::SeqCst),
            "the step stopped with the request"
        );
    }
}
