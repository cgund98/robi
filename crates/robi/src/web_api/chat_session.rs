use std::collections::HashSet;

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
    Json, Router,
};
use chrono::{DateTime, Utc};
use robi_core::ids::{SessionId, WorkspaceId};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    domain::{
        chat_session::model::{
            AgentMode, ChatSession as DomainChatSession, CreateChatSessionCommand, ModeOverride,
            ModeOverrideUpdate, ModelConfig, ModelConfigUpdate, UpdateChatSessionCommand,
        },
        error::ServiceError,
        settings::Mechanism,
    },
    web_api::state::AppState,
};

/// The `root` reason for a session created without a worktree, which is every
/// session unless the toggle asked for one.
pub const WORKTREE_OFF: &str = crate::domain::chat_session::model::WORKTREE_ROOT;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/chat_sessions",
            get(list_chat_sessions).post(create_chat_session),
        )
        .route(
            "/api/v1/chat_sessions/{id}",
            get(get_chat_session)
                .patch(update_chat_session)
                .delete(delete_chat_session),
        )
        .route(
            "/api/v1/chat_sessions/{id}/worktree",
            get(get_worktree).post(decide_worktree),
        )
        .with_state(state)
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions",
    request_body = CreateChatSession,
    responses(
        (status = 201, description = "Chat session created", body = ChatSession)
    )
)]
pub async fn create_chat_session(
    State(state): State<AppState>,
    Json(payload): Json<CreateChatSession>,
) -> Result<(StatusCode, Json<ChatSession>), ServiceError> {
    let workspace_id = parse_workspace_id(&payload.workspace_id)?;
    let sandbox_mechanism = parse_sandbox_choice(payload.sandbox_mechanism.as_deref())?;
    // MicroVM refuses a session in the main checkout on its first command. The
    // front ends lock the worktree switch on for it; this stops a client that
    // does not, before a row exists that could never run a command.
    if crate::agent::sandbox::session_mechanism::needs_worktree(sandbox_mechanism)
        && payload.worktree != Some(true)
    {
        return Err(ServiceError::BadRequest(
            "sandbox_mechanism microvm needs worktree: true: a microVM session runs only in its own worktree"
                .to_owned(),
        ));
    }
    let branch = payload
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if branch.is_some() && payload.worktree != Some(true) {
        return Err(ServiceError::BadRequest(
            "branch needs worktree: true: only a worktree has a branch of its own".to_owned(),
        ));
    }
    // Checked before the row exists, so a refused name leaves no session behind.
    let branch = match (&state.worktrees, branch) {
        (Some(worktrees), Some(name)) => {
            worktrees
                .check_requested_branch(workspace_id, Some(name))
                .await?
        }
        _ => None,
    };
    let session = state
        .chat_session_service
        .create_chat_session(CreateChatSessionCommand {
            workspace_id,
            title: payload.title,
            mode: parse_mode(payload.mode.as_deref())?,
            model_config: payload
                .model_config
                .map(ModelConfig::from)
                .unwrap_or_default(),
            sandbox_mechanism,
        })
        .await?;
    // The toggle starts off, so a session keeps to the workspace root unless it
    // asked for a tree. The record is written before the first send, so the gate
    // reads it instead of deciding again.
    let session = if payload.worktree == Some(true) {
        match &state.worktrees {
            Some(worktrees) => {
                worktrees.request(session.id, branch).await?;
                state
                    .chat_session_service
                    .get_chat_session(session.id)
                    .await?
            }
            // No harness in this process: the session works in the root, as any
            // session without a tree does.
            None => session,
        }
    } else {
        state
            .chat_session_service
            .set_worktree(
                session.id,
                crate::domain::chat_session::model::Worktree::root(WORKTREE_OFF.to_owned()),
            )
            .await?
    };
    tracing::info!(
        session = %session.id,
        workspace = %session.workspace_id,
        mode = session.mode.as_str(),
        worktree_on = payload.worktree == Some(true),
        "chat session created"
    );
    let running = running_sessions(&state).await;

    Ok((StatusCode::CREATED, Json(to_response(session, &running))))
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/chat_sessions",
    params(ListChatSessionsQuery),
    responses(
        (status = 200, description = "Chat sessions listed", body = Vec<ChatSession>)
    )
)]
pub async fn list_chat_sessions(
    State(state): State<AppState>,
    Query(query): Query<ListChatSessionsQuery>,
) -> Result<Json<Vec<ChatSession>>, ServiceError> {
    let workspace_id = match query.workspace_id.as_deref() {
        None => None,
        Some(value) => Some(parse_workspace_id(value)?),
    };
    let sessions = state
        .chat_session_service
        .list_chat_sessions(workspace_id)
        .await?;
    let running = running_sessions(&state).await;
    let sessions = sessions
        .into_iter()
        .map(|session| to_response(session, &running))
        .collect();

    Ok(Json(sessions))
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/chat_sessions/{id}",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "Chat session found", body = ChatSession)
    )
)]
pub async fn get_chat_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ChatSession>, ServiceError> {
    let id = parse_chat_session_id(&id)?;
    let session = state.chat_session_service.get_chat_session(id).await?;
    let running = running_sessions(&state).await;
    Ok(Json(to_response(session, &running)))
}

#[axum::debug_handler]
#[utoipa::path(
    patch,
    path = "/api/v1/chat_sessions/{id}",
    request_body = UpdateChatSession,
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "Chat session updated", body = ChatSession)
    )
)]
pub async fn update_chat_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(payload): Json<UpdateChatSession>,
) -> Result<Json<ChatSession>, ServiceError> {
    let id = parse_chat_session_id(&id)?;
    let session = state
        .chat_session_service
        .update_chat_session(UpdateChatSessionCommand {
            id,
            title: payload.title,
            allow_read: payload.path_allow_read,
            allow_write: payload.path_allow_write,
            deny_read: payload.path_deny_read,
            deny_write: payload.path_deny_write,
            allow_hosts: payload.allow_hosts,
            mcp_allows: None,
            mode: match payload.mode {
                Some(mode) => Some(parse_mode(Some(mode.as_str()))?),
                None => None,
            },
            model_config: payload.model_config.map(ModelConfigUpdate::from),
        })
        .await?;
    let running = running_sessions(&state).await;

    Ok(Json(to_response(session, &running)))
}

#[axum::debug_handler]
#[utoipa::path(
    delete,
    path = "/api/v1/chat_sessions/{id}",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 202, description = "The delete has started. `robi.session.v1.deleted` says when it is done", body = JobAccepted),
        (status = 404, description = "Chat session not found"),
        (status = 409, description = "Another process holds the session")
    )
)]
pub async fn delete_chat_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<JobAccepted>), ServiceError> {
    let id = parse_chat_session_id(&id)?;
    state.jobs.delete(id).await?;
    Ok((StatusCode::ACCEPTED, Json(JobAccepted::new(id, "delete"))))
}

/// A cleanup that runs after the response.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct JobAccepted {
    pub session_id: String,
    /// `delete` or `remove`.
    pub job: String,
}

impl JobAccepted {
    pub(crate) fn new(session: SessionId, job: &str) -> Self {
        Self {
            session_id: session.to_string(),
            job: job.to_owned(),
        }
    }
}

async fn running_sessions(state: &AppState) -> HashSet<SessionId> {
    state
        .chat_message_service
        .running_session_ids()
        .await
        .into_iter()
        .collect()
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/chat_sessions/{id}/worktree",
    params(("id" = String, Path, description = "Chat session id")),
    responses(
        (status = 200, description = "The session's worktree", body = WorktreeDetail),
        (status = 404, description = "The session has no worktree")
    )
)]
pub async fn get_worktree(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<WorktreeDetail>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let worktrees = state
        .worktrees
        .as_ref()
        .ok_or_else(|| ServiceError::NotFound(format!("{session} has no worktree")))?;
    Ok(Json(WorktreeDetail::from(worktrees.detail(session).await?)))
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/chat_sessions/{id}/worktree",
    params(("id" = String, Path, description = "Chat session id")),
    request_body = WorktreeDecision,
    responses(
        (status = 200, description = "The decision was applied. A setup it started is still running", body = WorktreeDetail),
        (status = 400, description = "Unknown action"),
        (status = 404, description = "The session has no worktree")
    )
)]
pub async fn decide_worktree(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<WorktreeDecision>,
) -> Result<Json<WorktreeDetail>, ServiceError> {
    let session = parse_chat_session_id(&id)?;
    let worktrees = state
        .worktrees
        .as_ref()
        .ok_or_else(|| ServiceError::NotFound(format!("{session} has no worktree")))?;
    // Returns once the decision is stored. A setup it starts runs in the
    // background; the row and `robi.session.v1.worktree` report its progress,
    // and the held instruction starts when the tree is ready.
    state
        .chat_message_service
        .runtime
        .decide_worktree(session, &body.action)
        .await?;
    tracing::info!(%session, action = body.action, "worktree decision applied");
    Ok(Json(WorktreeDetail::from(worktrees.detail(session).await?)))
}

/// What the worktree card and the window bar show.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct WorktreeDetail {
    pub path: String,
    pub branch: String,
    pub base: String,
    pub base_ref: String,
    /// `preparing`, `awaiting_setup`, `ready`, `setup_failed`, `removing`,
    /// `removed`, `merged`, or `root`.
    pub state: String,
    /// `create`, `host`, or `sandbox` while a setup step runs or after it failed.
    pub setup_phase: Option<String>,
    /// The failure for `setup_failed`, the reason for `root`, or a skipped-step
    /// note for `ready`.
    pub message: Option<String>,
    /// When the current phase began, RFC 3339.
    pub phase_started_at: Option<String>,
    /// The setup log beside the worktree. It may not exist yet.
    pub log_path: Option<String>,
    pub include: Vec<String>,
    pub pass_env: Vec<String>,
    pub host_setup: bool,
    pub sandbox_setup: bool,
    /// False when `worktree_host_setup` is `off` on this machine.
    pub host_setup_enabled: bool,
    /// `[worktrees.host] setup`, one command per entry.
    pub host_commands: Vec<String>,
    /// `[worktrees.host] teardown`, one command per entry.
    pub host_teardown: Vec<String>,
    /// `[worktrees.sandbox] setup`, one command per entry.
    pub sandbox_commands: Vec<String>,
    /// `unrestricted` or `deny`, when there is a sandbox section.
    pub sandbox_network: Option<String>,
    /// Whether the current setup digest is approved.
    pub approved: bool,
    /// Why the workspace's `mechanism` is still waiting for approval. Approving
    /// setup approves it too, so the card shows it beside the commands.
    pub mechanism_reason: Option<String>,
    pub uncommitted: usize,
    pub commits: usize,
    /// Whether **Undo squash** would put an older branch tip back.
    pub undo_available: bool,
}

impl From<crate::agent::worktree::Detail> for WorktreeDetail {
    fn from(detail: crate::agent::worktree::Detail) -> Self {
        Self {
            path: detail.worktree.path,
            branch: detail.worktree.branch,
            base: detail.worktree.base,
            base_ref: detail.worktree.base_ref,
            state: detail.worktree.state.as_str().to_owned(),
            setup_phase: detail
                .worktree
                .setup_phase
                .map(|phase| phase.as_str().to_owned()),
            message: detail.worktree.message,
            phase_started_at: detail
                .worktree
                .phase_started_at
                .map(|time| time.to_rfc3339()),
            log_path: detail.log_path,
            include: detail.include,
            pass_env: detail.pass_env,
            host_setup: detail.host_setup,
            sandbox_setup: detail.sandbox_setup,
            host_setup_enabled: detail.host_setup_enabled,
            host_commands: detail.host_commands,
            host_teardown: detail.host_teardown,
            sandbox_commands: detail.sandbox_commands,
            sandbox_network: detail.sandbox_network,
            approved: detail.approved,
            mechanism_reason: detail.mechanism_reason,
            uncommitted: detail.uncommitted,
            commits: detail.commits,
            undo_available: detail.undo_available,
        }
    }
}

/// One of `approve`, `skip`, `retry`, or `continue_without_setup`.
#[derive(Debug, Serialize, Deserialize, utoipa::ToSchema)]
pub struct WorktreeDecision {
    pub action: String,
}

fn to_response(session: DomainChatSession, running: &HashSet<SessionId>) -> ChatSession {
    ChatSession {
        has_pending_agent: running.contains(&session.id),
        turn_display: session.turn_display.as_str().to_owned(),
        id: session.id.to_string(),
        workspace_id: session.workspace_id.to_string(),
        title: session.title,
        path_allow_read: session.path_rules.allow_read,
        path_allow_write: session.path_rules.allow_write,
        path_deny_read: session.path_rules.deny_read,
        path_deny_write: session.path_rules.deny_write,
        allow_hosts: session.allow_hosts,
        mode: session.mode.as_str().to_owned(),
        model_config: ModelConfigBody::from(session.model_config),
        created_at: rfc3339(session.created_at),
        updated_at: rfc3339(session.updated_at),
        last_used_at: rfc3339(session.last_used_at),
        // A `root` session is sent too, with the reason it has no worktree, so
        // a user who turned worktrees on learns why this session did not get one.
        worktree: session.worktree.map(WorktreeBody::from),
        sandbox: SessionSandboxBody::from(session.sandbox),
        deleting: session.deleting_at.is_some(),
    }
}

pub(crate) fn parse_chat_session_id(value: &str) -> Result<SessionId, ServiceError> {
    parse_uuid(value, "id").map(SessionId::from_uuid)
}

fn parse_workspace_id(value: &str) -> Result<WorkspaceId, ServiceError> {
    parse_uuid(value, "workspace_id").map(WorkspaceId::from_uuid)
}

fn parse_mode(value: Option<&str>) -> Result<AgentMode, ServiceError> {
    AgentMode::parse(value.unwrap_or("agent")).map_err(ServiceError::BadRequest)
}

/// The session's sandbox choice. `None` and `default` both mean Default.
///
/// Strict on purpose: `Mechanism::parse` reads anything unknown as `os`, which
/// would accept `sandbox_mechanism: "container "` as the OS sandbox.
fn parse_sandbox_choice(value: Option<&str>) -> Result<Option<Mechanism>, ServiceError> {
    match value {
        None | Some("") | Some("default") => Ok(None),
        Some(value) => Mechanism::parse_strict(value).map(Some).ok_or_else(|| {
            ServiceError::BadRequest(format!(
                "sandbox_mechanism must be default, os, container, or microvm, not {value}"
            ))
        }),
    }
}

fn parse_uuid(value: &str, name: &str) -> Result<Uuid, ServiceError> {
    Uuid::parse_str(value).map_err(|_| ServiceError::BadRequest(format!("{name} must be a UUID")))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct CreateChatSession {
    pub workspace_id: String,
    /// Omitted, null, or empty leaves the chat session unnamed. The model writes a
    /// title after the first turn. Longer than
    /// [`CHAT_SESSION_TITLE_MAX_CHARS`](crate::domain::chat_session::service::CHAT_SESSION_TITLE_MAX_CHARS)
    /// is rejected.
    #[serde(default)]
    pub title: Option<String>,
    /// `ask`, `plan`, or `agent`. Omitted starts in agent mode.
    #[serde(default)]
    pub mode: Option<String>,
    /// Per-mode session overrides. Omitted keys inherit that mode's setting.
    #[serde(default)]
    pub model_config: Option<ModelConfigBody>,
    /// `true` gives the session its own worktree, built from the workspace's
    /// `[worktrees]` table or from the defaults when there is none. `false` or
    /// omitted works in the workspace root, which is the default: no tree is
    /// made and none counts against the cap.
    #[serde(default)]
    pub worktree: Option<bool>,
    /// The worktree's branch name, used as typed: no prefix is added and robi
    /// never renames it. Needs `worktree: true`. Omitted, null, or empty lets
    /// robi name it. A name that exists as a local branch, or only on a
    /// remote, is checked out (tracking the remote one) instead of made, and
    /// robi never deletes it. Rejected when `git check-ref-format --branch`
    /// refuses it, when it does not match `worktree_branch_pattern` (or the
    /// table's `branch_pattern`), when another session's worktree owns it, or
    /// when it is checked out somewhere.
    #[serde(default)]
    pub branch: Option<String>,
    /// `default`, `os`, `container`, or `microvm`. Omitted or `default` lets the
    /// first sandboxed command decide, from the global setting and then the
    /// workspace file. Any other value is the user's choice for this session and
    /// is fixed at create. An unknown value is rejected rather than read as
    /// `os`, and the field cannot be changed later. `microvm` needs
    /// `worktree: true`, and is rejected without it: a microVM session runs only
    /// in its own worktree.
    #[serde(default)]
    pub sandbox_mechanism: Option<String>,
}

/// Model and effort for one mode. Absent keys inherit the setting.
#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ModeOverrideBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

impl ModeOverrideBody {
    fn is_empty(&self) -> bool {
        self.model.is_none() && self.reasoning_effort.is_none()
    }
}

impl From<ModeOverride> for ModeOverrideBody {
    fn from(override_for_mode: ModeOverride) -> Self {
        Self {
            model: override_for_mode.model,
            reasoning_effort: override_for_mode.reasoning_effort,
        }
    }
}

impl From<ModeOverrideBody> for ModeOverride {
    fn from(body: ModeOverrideBody) -> Self {
        Self {
            model: body.model,
            reasoning_effort: body.reasoning_effort,
        }
    }
}

/// Stored per-mode overrides. An absent mode inherits its setting.
#[derive(Debug, Clone, Default, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ModelConfigBody {
    #[serde(default, skip_serializing_if = "ModeOverrideBody::is_empty")]
    pub agent: ModeOverrideBody,
    #[serde(default, skip_serializing_if = "ModeOverrideBody::is_empty")]
    pub ask: ModeOverrideBody,
    #[serde(default, skip_serializing_if = "ModeOverrideBody::is_empty")]
    pub plan: ModeOverrideBody,
}

impl From<ModelConfig> for ModelConfigBody {
    fn from(config: ModelConfig) -> Self {
        Self {
            agent: config.agent.into(),
            ask: config.ask.into(),
            plan: config.plan.into(),
        }
    }
}

impl From<ModelConfigBody> for ModelConfig {
    fn from(body: ModelConfigBody) -> Self {
        Self {
            agent: body.agent.into(),
            ask: body.ask.into(),
            plan: body.plan.into(),
        }
    }
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct UpdateChatSession {
    /// When set, replaces the title. Omitted leaves the stored title alone.
    #[serde(default)]
    pub title: Option<String>,
    /// Extra read-allow regexes, appended after the built-in list. The furthest match wins; at the same end byte, more literals win.
    #[serde(default)]
    pub path_allow_read: Option<Vec<String>>,
    /// Regexes. Ranked the same way as read allows. A parent match does not outrank a more specific write deny.
    #[serde(default)]
    pub path_allow_write: Option<Vec<String>>,
    /// Regexes matched against the workspace-relative path. A match denies a read.
    #[serde(default)]
    pub path_deny_read: Option<Vec<String>>,
    /// Regexes matched against the workspace-relative path. A match denies a write.
    #[serde(default)]
    pub path_deny_write: Option<Vec<String>>,
    /// Hostnames `web_fetch` may call without another approval. A present list replaces the stored list.
    #[serde(default)]
    pub allow_hosts: Option<Vec<String>>,
    /// `ask`, `plan`, or `agent`. Omitted leaves the stored mode.
    #[serde(default)]
    pub mode: Option<String>,
    /// Merge into the stored per-mode overrides. A null key clears that override. An omitted key stays.
    #[serde(default)]
    pub model_config: Option<ModelConfigPatch>,
}

/// One mode's model and effort patch.
///
/// `None` means the key was omitted. `Some(None)` clears it. `Some(Some)` sets it.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub struct ModeOverridePatch {
    /// Catalog model id. Null clears the session override.
    #[serde(default, deserialize_with = "some_or_absent")]
    pub model: Option<Option<String>>,
    /// `low`, `medium`, or `high`. Null clears the session override.
    #[serde(default, deserialize_with = "some_or_absent")]
    pub reasoning_effort: Option<Option<String>>,
}

impl From<ModeOverridePatch> for ModeOverrideUpdate {
    fn from(patch: ModeOverridePatch) -> Self {
        Self {
            model: patch.model,
            reasoning_effort: patch.reasoning_effort,
        }
    }
}

/// Per-mode session overrides. An omitted mode stays as stored.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
pub struct ModelConfigPatch {
    #[serde(default)]
    pub agent: Option<ModeOverridePatch>,
    #[serde(default)]
    pub ask: Option<ModeOverridePatch>,
    #[serde(default)]
    pub plan: Option<ModeOverridePatch>,
}

/// `None` when the key is absent. `Some(None)` when the key is null.
fn some_or_absent<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: serde::Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}

impl From<ModelConfigPatch> for ModelConfigUpdate {
    fn from(patch: ModelConfigPatch) -> Self {
        Self {
            agent: patch.agent.map(ModeOverrideUpdate::from),
            ask: patch.ask.map(ModeOverrideUpdate::from),
            plan: patch.plan.map(ModeOverrideUpdate::from),
        }
    }
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListChatSessionsQuery {
    pub workspace_id: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ChatSession {
    pub id: String,
    pub workspace_id: String,
    /// Absent until the model names the chat session after the first turn, or a
    /// create/rename supplies one.
    pub title: Option<String>,
    pub path_allow_read: Vec<String>,
    pub path_allow_write: Vec<String>,
    pub path_deny_read: Vec<String>,
    pub path_deny_write: Vec<String>,
    /// Hosts this session may fetch without another approval card.
    pub allow_hosts: Vec<String>,
    /// `ask`, `plan`, or `agent`.
    pub mode: String,
    pub model_config: ModelConfigBody,
    pub created_at: String,
    pub updated_at: String,
    pub last_used_at: String,
    /// True while this session's actor is running. Read from memory, not the database.
    pub has_pending_agent: bool,
    /// Display summary of the latest turn: `idle`, `pending`, `awaiting_approval`, or `failed`.
    pub turn_display: String,
    /// The session's own git worktree, or null when it works in the workspace root.
    pub worktree: Option<WorktreeBody>,
    /// The sandbox this session runs in. Fixed after create.
    pub sandbox: SessionSandboxBody,
    /// A delete is running. The session takes no more changes, and goes when it
    /// finishes.
    pub deleting: bool,
}

/// The sandbox a session runs in.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SessionSandboxBody {
    /// `os`, `container`, or `microvm`. Null on a Default session that has not
    /// run a sandboxed command yet.
    pub mechanism: Option<String>,
    /// `default` or `override`.
    pub source: String,
}

impl From<crate::domain::chat_session::model::SessionSandbox> for SessionSandboxBody {
    fn from(sandbox: crate::domain::chat_session::model::SessionSandbox) -> Self {
        Self {
            mechanism: sandbox
                .mechanism
                .map(|mechanism| mechanism.as_str().to_owned()),
            source: sandbox.source.as_str().to_owned(),
        }
    }
}

/// Where a session's work lives, when the chat's worktree toggle is on.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct WorktreeBody {
    /// Absolute path of the worktree directory.
    pub path: String,
    /// The branch, for example `robi/0193ab12`.
    pub branch: String,
    /// The commit the branch started from, as a full SHA.
    pub base: String,
    /// What the table's `base` said, for display: `HEAD`, `origin/main`.
    pub base_ref: String,
    /// `preparing`, `awaiting_setup`, `ready`, `setup_failed`, `removed`,
    /// `merged`, or `root`.
    pub state: String,
    /// `create`, `host`, or `sandbox` while a setup step runs or after it
    /// failed. Null otherwise.
    pub setup_phase: Option<String>,
    /// The failure for `setup_failed`, the reason for `root`, a note for
    /// `ready` (a skipped step, a tree made again, a merge that kept the tree),
    /// how `removed` happened, or `merged into <branch> at <sha>`. Null
    /// otherwise.
    pub message: Option<String>,
    /// When the current phase began, RFC 3339. Null when no phase is set.
    pub phase_started_at: Option<String>,
    /// The branch a merge that is running lands on. Null when none runs.
    pub merge_target: Option<String>,
    /// The running request is a **Sync with base**, not a merge:
    /// `merge_target` is the base it rebases onto, and nothing lands.
    pub merge_sync: bool,
    /// Where the branch name came from: `generated` (robi named it and renames
    /// it once from the first title), `user` (typed at create or renamed; never
    /// renamed by robi), or `existing` (the branch was there before the
    /// session; never renamed or deleted by robi).
    pub branch_source: String,
}

impl From<crate::domain::chat_session::model::Worktree> for WorktreeBody {
    fn from(worktree: crate::domain::chat_session::model::Worktree) -> Self {
        Self {
            path: worktree.path,
            branch: worktree.branch,
            base: worktree.base,
            base_ref: worktree.base_ref,
            state: worktree.state.as_str().to_owned(),
            setup_phase: worktree.setup_phase.map(|phase| phase.as_str().to_owned()),
            message: worktree.message,
            phase_started_at: worktree.phase_started_at.map(|time| time.to_rfc3339()),
            merge_sync: worktree.merge.as_ref().is_some_and(|merge| merge.is_sync()),
            merge_target: worktree.merge.map(|merge| merge.target),
            branch_source: worktree.branch_source.as_str().to_owned(),
        }
    }
}

fn rfc3339(timestamp: DateTime<Utc>) -> String {
    timestamp.to_rfc3339()
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::domain::chat_session::lease::MemoryLocks;
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use axum::extract::{Path, State};
    use robi_core::ids::{SessionId, ToolCallId};
    use robi_core::store::MessageStore;
    use uuid::Uuid;

    use crate::{
        adapters::{
            chat_message::SqliteMessageStore, chat_session::repo::SqliteChatSessionRepository,
            sqlite, workspace::repo::SqliteWorkspaceRepository,
        },
        domain::{
            chat_message::{
                runtime::{ChatRuntime, SubmitOutcome},
                service::ChatMessageService,
            },
            chat_session::{
                model::{AgentMode, CreateChatSessionCommand},
                service::ChatSessionService,
            },
            error::ServiceError,
            events::EventBus,
            settings::{memory::MemorySettingsStore, store::SettingsStore, SettingsService},
            workspace::service::WorkspaceService,
        },
        web_api::state::AppState,
    };

    use super::{delete_chat_session, ModelConfigPatch};

    #[test]
    fn a_null_key_clears_and_an_omitted_key_stays() {
        let cleared: ModelConfigPatch =
            serde_json::from_str(r#"{"ask":{"reasoning_effort":null}}"#).unwrap();
        assert!(cleared.agent.is_none());
        let ask = cleared.ask.unwrap();
        assert_eq!(ask.model, None);
        assert_eq!(ask.reasoning_effort, Some(None));

        let set: ModelConfigPatch =
            serde_json::from_str(r#"{"plan":{"model":"glm-5.2"}}"#).unwrap();
        let plan = set.plan.unwrap();
        assert_eq!(plan.model, Some(Some("glm-5.2".into())));
        assert_eq!(plan.reasoning_effort, None);
    }

    /// Records every `stop` it was asked to perform.
    pub(crate) struct RecordingRuntime {
        stopped: Mutex<Vec<SessionId>>,
    }

    impl RecordingRuntime {
        pub(crate) fn new() -> Self {
            Self {
                stopped: Mutex::new(Vec::new()),
            }
        }

        fn stopped(&self) -> Vec<SessionId> {
            self.stopped.lock().expect("runtime lock").clone()
        }
    }

    #[async_trait]
    impl ChatRuntime for RecordingRuntime {
        async fn submit(
            &self,
            _session: SessionId,
            _instruction: String,
            _images: Vec<robi_core::message::ImageAttachment>,
            _files: Vec<robi_core::message::FileAttachment>,
        ) -> Result<SubmitOutcome, ServiceError> {
            Ok(SubmitOutcome::Accepted)
        }

        async fn running_session_ids(&self) -> Vec<SessionId> {
            Vec::new()
        }

        async fn decide(
            &self,
            _session: SessionId,
            _call: ToolCallId,
            _reject: Option<String>,
        ) -> Result<(), ServiceError> {
            Ok(())
        }

        async fn stop(&self, session: SessionId) -> Result<(), ServiceError> {
            self.stopped.lock().expect("runtime lock").push(session);
            Ok(())
        }

        async fn compact(&self, _session: SessionId) -> Result<(), ServiceError> {
            Ok(())
        }
    }

    pub(crate) async fn state_with(runtime: Arc<dyn ChatRuntime>) -> AppState {
        let url = format!(
            "sqlite://file:robi-delete-{}?mode=memory&cache=shared",
            Uuid::now_v7().simple()
        );
        let pool = Arc::new(sqlite::init_pool(&url).await.expect("pool"));
        let workspaces = Arc::new(SqliteWorkspaceRepository::new(Arc::clone(&pool)));
        let workspace_service = Arc::new(WorkspaceService {
            repository: workspaces.clone(),
            asset_cleaner: None,
        });
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(SqliteChatSessionRepository::new(Arc::clone(&pool))),
            workspaces,
            events: None,
            session_cleaner: None,
        });
        let store: Arc<dyn MessageStore> = Arc::new(SqliteMessageStore::new(
            Arc::clone(&pool),
            crate::adapters::session_blobs::SessionBlobs::new(
                std::env::temp_dir().join(format!("robi-delete-blobs-{}", Uuid::now_v7().simple())),
            ),
        ));
        let chat_message_service = Arc::new(ChatMessageService {
            namer: None,
            sessions: Arc::clone(&sessions),
            runtime,
            store,
            locks: Arc::new(MemoryLocks::new()),
        });
        AppState {
            workspace_service,
            chat_session_service: sessions,
            jobs: crate::agent::worktree::jobs::Jobs::new(Arc::clone(&chat_message_service), None),
            chat_message_service,
            settings_service: Arc::new(SettingsService {
                store: Arc::new(MemorySettingsStore::new()) as Arc<dyn SettingsStore>,
            }),
            event_bus: Arc::new(EventBus::new()),
            mcp: None,
            originals: Arc::new(crate::agent::compress::MemoryOriginals::default()),
            image_source: Arc::new(crate::adapters::chat_image_store::MemoryImageStore::new()),
            locks: Arc::new(crate::domain::chat_session::lease::MemoryLocks::new()),
            worktrees: None,
            commit_drafter: None,
            change_requests: None,
            change_request_drafter: None,
        }
    }

    #[tokio::test]
    async fn a_session_without_the_toggle_works_in_the_workspace_root() {
        use super::{create_chat_session, CreateChatSession, WORKTREE_OFF};
        use axum::Json;

        let state = state_with(Arc::new(RecordingRuntime::new())).await;
        let root = std::env::temp_dir().join(format!("robi-wt-off-{}", Uuid::now_v7().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let workspace = state
            .workspace_service
            .open_workspace(root.to_str().unwrap())
            .await
            .unwrap();
        let create = |worktree: Option<bool>| CreateChatSession {
            workspace_id: workspace.workspace.id.to_string(),
            title: None,
            mode: None,
            model_config: None,
            worktree,
            branch: None,
            sandbox_mechanism: None,
        };

        for off in [None, Some(false)] {
            let (_, Json(session)) = create_chat_session(State(state.clone()), Json(create(off)))
                .await
                .unwrap();
            let worktree = session.worktree.expect("a root record");
            assert_eq!(worktree.state, "root");
            assert_eq!(worktree.message.as_deref(), Some(WORKTREE_OFF));
        }

        // This state has no harness, so asking for a tree leaves no record and
        // the session works in the root.
        let (_, Json(asked)) = create_chat_session(State(state.clone()), Json(create(Some(true))))
            .await
            .unwrap();
        assert!(asked.worktree.is_none());
    }

    #[tokio::test]
    async fn the_sandbox_choice_is_stored_and_an_unknown_one_is_a_400() {
        use super::{create_chat_session, CreateChatSession};
        use axum::Json;

        let state = state_with(Arc::new(RecordingRuntime::new())).await;
        let root = std::env::temp_dir().join(format!("robi-sandbox-{}", Uuid::now_v7().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let workspace = state
            .workspace_service
            .open_workspace(root.to_str().unwrap())
            .await
            .unwrap();
        let create = |sandbox_mechanism: Option<&str>| CreateChatSession {
            workspace_id: workspace.workspace.id.to_string(),
            title: None,
            mode: None,
            model_config: None,
            worktree: None,
            branch: None,
            sandbox_mechanism: sandbox_mechanism.map(str::to_owned),
        };

        // Absent and `default` are the same thing: nothing stored yet.
        for choice in [None, Some("default")] {
            let (_, Json(session)) =
                create_chat_session(State(state.clone()), Json(create(choice)))
                    .await
                    .unwrap();
            assert_eq!(session.sandbox.mechanism, None);
            assert_eq!(session.sandbox.source, "default");
        }

        let (_, Json(session)) =
            create_chat_session(State(state.clone()), Json(create(Some("container"))))
                .await
                .unwrap();
        assert_eq!(session.sandbox.mechanism.as_deref(), Some("container"));
        assert_eq!(session.sandbox.source, "override");

        // MicroVM runs only in its own worktree, so it comes with the switch on.
        let microvm = |worktree: Option<bool>| CreateChatSession {
            worktree,
            ..create(Some("microvm"))
        };
        let (_, Json(session)) =
            create_chat_session(State(state.clone()), Json(microvm(Some(true))))
                .await
                .unwrap();
        assert_eq!(session.sandbox.mechanism.as_deref(), Some("microvm"));
        assert_eq!(session.sandbox.source, "override");
        for off in [None, Some(false)] {
            let err = match create_chat_session(State(state.clone()), Json(microvm(off))).await {
                Ok(_) => panic!("microvm without a worktree ({off:?}) must be refused"),
                Err(err) => err,
            };
            assert!(
                matches!(err, ServiceError::BadRequest(ref message) if message.contains("worktree")),
                "{off:?}: {err:?}"
            );
        }

        // Anything else is refused, including a value `Mechanism::parse` would
        // silently read as `os`.
        for bad in ["firecracker", "container ", "OS"] {
            let err = match create_chat_session(State(state.clone()), Json(create(Some(bad)))).await
            {
                Ok(_) => panic!("{bad} must be refused"),
                Err(err) => err,
            };
            assert!(
                matches!(err, ServiceError::BadRequest(ref message) if message.contains("sandbox_mechanism")),
                "{bad}: {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_patch_never_changes_the_sandbox() {
        // The request type has no such field, and serde drops what it does not
        // know, so a client cannot smuggle one through `PATCH`.
        let patch: super::UpdateChatSession = serde_json::from_str(
            r#"{"sandbox_mechanism":"microvm","sandbox":{"mechanism":"microvm","source":"override"}}"#,
        )
        .unwrap();
        assert_eq!(patch.mode, None);
        assert!(patch.model_config.is_none());
    }

    #[tokio::test]
    async fn delete_stops_the_running_actor_before_removing_the_row() {
        let runtime = Arc::new(RecordingRuntime::new());
        let state = state_with(runtime.clone()).await;
        let root = std::env::temp_dir().join(format!("robi-delete-{}", Uuid::now_v7().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let workspace = state
            .workspace_service
            .open_workspace(root.to_str().unwrap())
            .await
            .unwrap();
        let session = state
            .chat_session_service
            .create_chat_session(CreateChatSessionCommand {
                workspace_id: workspace.workspace.id,
                title: None,
                mode: AgentMode::Agent,
                model_config: Default::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();

        let (status, accepted) =
            delete_chat_session(State(state.clone()), Path(session.id.to_string()))
                .await
                .unwrap();
        assert_eq!(status, axum::http::StatusCode::ACCEPTED);
        assert_eq!(accepted.job, "delete");
        state.jobs.wait(session.id).await;
        assert_eq!(runtime.stopped(), vec![session.id]);
        assert!(state
            .chat_session_service
            .get_chat_session(session.id)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn delete_of_a_missing_session_is_not_found_and_does_not_stop() {
        let runtime = Arc::new(RecordingRuntime::new());
        let state = state_with(runtime.clone()).await;
        let missing = SessionId::new();

        let error = delete_chat_session(State(state), Path(missing.to_string()))
            .await
            .unwrap_err();
        assert_eq!(error, ServiceError::NotFound(missing.to_string()));
        assert!(runtime.stopped().is_empty());
    }
}
