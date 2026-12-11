//! Axum routes for the local API.
//!
//! Depends on `domain`. Does not depend on `adapters`.

use std::time::{Duration, Instant};

use axum::{
    extract::Request,
    middleware::{from_fn, Next},
    response::Response,
    routing::get,
    Router,
};
use utoipa::OpenApi;

use crate::web_api::state::AppState;

pub mod change_request;
pub mod chat_message;
pub mod chat_session;
pub mod editor;
pub mod error;
pub mod events;
pub mod models;
pub mod settings;
pub mod state;
pub mod workspace;
pub mod worktree;

pub fn router(state: AppState) -> Router {
    let router = Router::new()
        .route("/api/v1/health", get(health_check))
        .with_state(state.clone())
        .merge(workspace::router(state.clone()))
        .merge(editor::router(state.clone()))
        .merge(chat_session::router(state.clone()))
        .merge(worktree::router(state.clone()))
        .merge(change_request::router(state.clone()))
        .merge(chat_message::router(state.clone()))
        .merge(settings::router(state.clone()))
        .merge(models::router(state.clone()))
        .merge(events::router(state.clone()));
    router.layer(from_fn(log_requests))
}

const SLOW_REQUEST: Duration = Duration::from_secs(2);

/// A warning when the response is outside 2xx, and another when the handler
/// takes 2 seconds or longer. Timing ends when the handler returns the
/// response, including a stream that later fails in the body.
async fn log_requests(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let started = Instant::now();
    let response = next.run(request).await;
    let status = response.status();
    let elapsed = started.elapsed();
    if !status.is_success() {
        tracing::warn!(%method, %path, %status, "request failed");
    }
    if elapsed >= SLOW_REQUEST {
        tracing::warn!(
            %method,
            %path,
            %status,
            elapsed_ms = elapsed.as_millis(),
            "slow request"
        );
    }
    response
}

/// The whole OpenAPI document.
pub fn openapi() -> utoipa::openapi::OpenApi {
    ApiDoc::openapi()
}

#[utoipa::path(
    get,
    path = "/api/v1/health",
    responses(
        (status = 200, description = "Health check", body = String)
    )
)]
async fn health_check() -> &'static str {
    "Ok"
}

#[derive(OpenApi)]
#[openapi(
    paths(
        health_check,
        workspace::create_workspace,
        workspace::list_workspaces,
        workspace::get_workspace,
        workspace::delete_workspace,
        workspace::list_skills,
        workspace::list_mcp_servers,
        workspace::focus_mcp,
        workspace::get_mcp_config,
        workspace::trust_mcp_project,
        workspace::untrust_mcp_project,
        editor::list_editors,
        editor::open_path,
        editor::reveal_path,
        editor::resolve_paths,
        workspace::read_workspace_file,
        workspace::get_workspace_sandbox,
        chat_session::create_chat_session,
        chat_session::list_chat_sessions,
        chat_session::get_chat_session,
        chat_session::update_chat_session,
        chat_session::delete_chat_session,
        chat_session::get_worktree,
        chat_session::decide_worktree,
        worktree::list_worktrees,
        worktree::remove_orphan,
        worktree::remove_worktree,
        worktree::preview_commit,
        worktree::commit_worktree,
        worktree::draft_commit_message,
        worktree::ask_agent_to_fix_hooks,
        worktree::squash_worktree,
        worktree::undo_squash,
        worktree::sync_worktree,
        worktree::change_worktree_base,
        worktree::rename_worktree_branch,
        worktree::preview_merge,
        worktree::start_merge,
        worktree::continue_merge,
        worktree::abort_merge,
        worktree::take_side,
        worktree::ask_agent,
        change_request::change_request_status,
        change_request::push_branch,
        change_request::open_change_request,
        change_request::draft_change_request,
        change_request::link_change_request,
        change_request::refresh_change_request,
        change_request::change_request_feedback,
        change_request::send_feedback,
        change_request::dismiss_feedback,
        chat_message::submit_instruction,
        chat_message::list_chat_messages,
        chat_message::get_chat_message,
        chat_message::decide_tool_call,
        chat_message::get_tool_original,
        chat_message::stop_agent,
        chat_message::compact_session,
        settings::list_settings,
        settings::get_setting,
        settings::set_setting,
        settings::delete_setting,
        models::list_models,
        events::stream_events
    ),
    components(schemas(
        workspace::CreateWorkspace,
        workspace::Workspace,
        workspace::SkillEntry,
        workspace::McpServer,
        workspace::McpConfig,
        editor::EditorList,
        editor::EditorEntry,
        editor::OpenPath,
        editor::RevealPath,
        editor::ResolvePaths,
        editor::ResolvedPaths,
        editor::ResolvedPathEntry,
        workspace::WorkspaceFile,
        workspace::WorkspaceSandboxBody,
        chat_session::CreateChatSession,
        chat_session::UpdateChatSession,
        chat_session::ChatSession,
        chat_session::WorktreeBody,
        chat_session::SessionSandboxBody,
        chat_session::WorktreeDetail,
        chat_session::WorktreeDecision,
        worktree::WorktreeListBody,
        change_request::ChangeRequestBody,
        change_request::ChangeRequestStatusBody,
        change_request::PushBranch,
        change_request::PushResultBody,
        change_request::OpenChangeRequest,
        change_request::LinkChangeRequest,
        change_request::ChangeRequestDraftBody,
        change_request::FeedbackItemBody,
        change_request::FeedbackBody,
        change_request::FeedbackIds,
        worktree::WorktreeEntryBody,
        worktree::OrphanBody,
        chat_session::JobAccepted,
        worktree::CommitWorktree,
        worktree::DraftCommitMessage,
        worktree::CommitDraftBody,
        worktree::SquashWorktree,
        worktree::ChangedFileBody,
        worktree::BranchCommitBody,
        worktree::CommitPreviewBody,
        worktree::CommitResultBody,
        worktree::RenameBranch,
        worktree::ChangeBase,
        worktree::StartMerge,
        worktree::ContinueMerge,
        worktree::TakeSide,
        worktree::AskAgent,
        worktree::MergeStatusBody,
        worktree::MergeBranchBody,
        worktree::MergePreviewBody,
        chat_session::ModelConfigBody,
        chat_session::ModeOverrideBody,
        chat_session::ModelConfigPatch,
        chat_session::ModeOverridePatch,
        chat_message::SubmitInstruction,
        chat_message::DecideToolCall,
        chat_message::AcceptedInstruction,
        chat_message::StoppedAgent,
        chat_message::CompactingAgent,
        chat_message::ChatMessage,
        chat_message::ChatSkill,
        chat_message::ChatToolCall,
        chat_message::ToolOriginal,
        chat_message::ChatUsage,
        settings::SetSetting,
        settings::SettingResponse,
        models::CatalogModel
    )),
    tags(
        (name = "robi", description = "Robi API")
    )
)]
struct ApiDoc;
