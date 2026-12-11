//! Open a path in the user's editor, reveal it, and check which reply paths
//! exist. Every path resolves in the session's root: its worktree while that is
//! on disk, else the workspace root.

use std::path::PathBuf;

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::workspace::parse_workspace_id;
use crate::agent::workspace::{editors, launch, PathKind};
use crate::domain::error::ServiceError;
use crate::domain::settings::editor as choice;
use crate::web_api::state::AppState;

/// The most paths one resolve call may name.
const MAX_RESOLVE: usize = 200;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/editors", get(list_editors))
        .route("/api/v1/workspaces/{id}/open", post(open_path))
        .route("/api/v1/workspaces/{id}/reveal", post(reveal_path))
        .route("/api/v1/workspaces/{id}/paths/resolve", post(resolve_paths))
        .with_state(state)
}

/// The root for `session` in workspace `id`. See [`launch::root_for`].
pub(crate) async fn root_for(
    state: &AppState,
    id: robi_core::ids::WorkspaceId,
    session: Option<&str>,
) -> Result<PathBuf, ServiceError> {
    let session = session
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            Uuid::parse_str(value)
                .map(robi_core::ids::SessionId::from_uuid)
                .map_err(|_| ServiceError::BadRequest("session_id must be a UUID".into()))
        })
        .transpose()?;
    launch::root_for(
        &state.workspace_service,
        &state.chat_session_service,
        id,
        session,
    )
    .await
}

#[derive(Debug, Deserialize)]
pub struct EditorQuery {
    /// `true` looks for editors again instead of using the cached result.
    #[serde(default)]
    pub refresh: bool,
}

/// One editor robi knows.
#[derive(Serialize, utoipa::ToSchema)]
pub struct EditorEntry {
    /// `zed`, `cursor`, `vscode`, `vscode-insiders`, `system`, or `custom`.
    pub id: String,
    pub name: String,
}

/// What robi found and what a click opens with.
#[derive(Serialize, utoipa::ToSchema)]
pub struct EditorList {
    /// Every known editor, in Auto order.
    pub known: Vec<EditorEntry>,
    /// The known editors found on this machine, in Auto order.
    pub detected: Vec<EditorEntry>,
    /// The stored `editor` setting. Absent is Auto.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub configured: Option<String>,
    /// What a click opens with now.
    pub resolved: EditorEntry,
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/editors",
    params(("refresh" = Option<bool>, Query, description = "Look for editors again")),
    responses((status = 200, description = "Known, detected, and resolved editors", body = EditorList))
)]
pub async fn list_editors(
    State(state): State<AppState>,
    Query(query): Query<EditorQuery>,
) -> Result<Json<EditorList>, ServiceError> {
    if query.refresh {
        crate::agent::blocking::call(editors::refresh)
            .await
            .map_err(ServiceError::BadRequest)?;
    }
    let (resolved, detected) = launch::choose(&state.settings_service, None).await?;
    let configured = state
        .settings_service
        .get(crate::domain::settings::keys::EDITOR)
        .await?
        .value;
    let entry = |id: &str, name: &str| EditorEntry {
        id: id.to_owned(),
        name: name.to_owned(),
    };
    Ok(Json(EditorList {
        known: choice::KNOWN
            .iter()
            .map(|known| entry(known.id, known.name))
            .collect(),
        detected: detected
            .iter()
            .map(|found| entry(found.editor.id, found.editor.name))
            .collect(),
        configured,
        resolved: entry(resolved.id(), resolved.name()),
    }))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct OpenPath {
    /// Root-relative path. Absent or blank opens the root as a folder. `..` and
    /// a path that resolves outside the root are refused.
    #[serde(default)]
    pub path: Option<String>,
    /// 1-based line. Ignored for a folder.
    #[serde(default)]
    pub line: Option<u32>,
    /// Resolve in this session's worktree while it is on disk.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Open with this editor instead of the `editor` setting.
    #[serde(default)]
    pub editor: Option<String>,
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/workspaces/{id}/open",
    params(("id" = String, Path, description = "Workspace id")),
    request_body = OpenPath,
    responses(
        (status = 204, description = "The editor was started, or it was still running after 10 seconds"),
        (status = 400, description = "The path is outside the root, the editor is not installed, or it failed to start or exited within 10 seconds"),
        (status = 404, description = "The workspace or session does not exist, or the session is in another workspace")
    )
)]
pub async fn open_path(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<OpenPath>,
) -> Result<StatusCode, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let root = root_for(&state, id, body.session_id.as_deref()).await?;
    let (choice, detected) =
        launch::choose(&state.settings_service, body.editor.as_deref()).await?;
    let program = crate::agent::workspace::program_for(&choice, &detected)?;
    let relative = body.path.unwrap_or_default();
    let line = body.line;
    crate::agent::blocking::call(move || {
        let target = crate::agent::workspace::target_inside(&root, &relative, line)?;
        crate::agent::workspace::open(&program, &root, &target)
    })
    .await
    .map_err(ServiceError::BadRequest)??;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct RevealPath {
    /// Root-relative path. Absent or blank reveals the root.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/workspaces/{id}/reveal",
    params(("id" = String, Path, description = "Workspace id")),
    request_body = RevealPath,
    responses(
        (status = 204, description = "The file manager was started"),
        (status = 400, description = "The path is outside the root, or the file manager failed")
    )
)]
pub async fn reveal_path(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<RevealPath>,
) -> Result<StatusCode, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let root = root_for(&state, id, body.session_id.as_deref()).await?;
    let relative = body.path.unwrap_or_default();
    crate::agent::blocking::call(move || {
        let target = crate::agent::workspace::target_inside(&root, &relative, None)?;
        crate::agent::workspace::run(&crate::agent::workspace::reveal_argv(target.path()))
    })
    .await
    .map_err(ServiceError::BadRequest)??;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub struct ResolvePaths {
    /// Candidate paths from a reply, as written. At most 200.
    pub paths: Vec<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ResolvedPathEntry {
    pub path: String,
    /// `file`, `dir`, or `missing`. `~`, a path outside the root, and the root
    /// itself are `missing`.
    pub kind: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct ResolvedPaths {
    /// One entry per request path, in order.
    pub paths: Vec<ResolvedPathEntry>,
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/workspaces/{id}/paths/resolve",
    params(("id" = String, Path, description = "Workspace id")),
    request_body = ResolvePaths,
    responses(
        (status = 200, description = "What each path names inside the root", body = ResolvedPaths),
        (status = 400, description = "More than 200 paths")
    )
)]
pub async fn resolve_paths(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(body): Json<ResolvePaths>,
) -> Result<Json<ResolvedPaths>, ServiceError> {
    if body.paths.len() > MAX_RESOLVE {
        return Err(ServiceError::BadRequest(format!(
            "at most {MAX_RESOLVE} paths per request"
        )));
    }
    let id = parse_workspace_id(&id)?;
    let root = root_for(&state, id, body.session_id.as_deref()).await?;
    let paths = body.paths;
    let entries = crate::agent::blocking::call(move || {
        let kinds = crate::agent::workspace::path_kinds(&root, &paths);
        paths
            .into_iter()
            .zip(kinds)
            .map(|(path, kind)| ResolvedPathEntry {
                path,
                kind: match kind {
                    PathKind::File => "file",
                    PathKind::Dir => "dir",
                    PathKind::Missing => "missing",
                }
                .to_owned(),
            })
            .collect()
    })
    .await
    .map_err(ServiceError::BadRequest)?;
    Ok(Json(ResolvedPaths { paths: entries }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::extract::{Path, State};
    use axum::Json;
    use uuid::Uuid;

    use super::*;
    use crate::domain::chat_session::model::{
        AgentMode, CreateChatSessionCommand, Worktree, WorktreeState,
    };
    use crate::web_api::chat_session::tests::{state_with, RecordingRuntime};

    fn dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("robi-{label}-{}", Uuid::now_v7().simple()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        dir.canonicalize().unwrap()
    }

    async fn workspace(state: &AppState, root: &std::path::Path) -> robi_core::ids::WorkspaceId {
        state
            .workspace_service
            .open_workspace(root.to_str().unwrap())
            .await
            .unwrap()
            .workspace
            .id
    }

    async fn session_in(
        state: &AppState,
        workspace: robi_core::ids::WorkspaceId,
        tree: Option<(&std::path::Path, WorktreeState)>,
    ) -> robi_core::ids::SessionId {
        let session = state
            .chat_session_service
            .create_chat_session(CreateChatSessionCommand {
                workspace_id: workspace,
                title: None,
                mode: AgentMode::Agent,
                model_config: Default::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();
        if let Some((path, worktree_state)) = tree {
            state
                .chat_session_service
                .set_worktree(
                    session.id,
                    Worktree {
                        path: path.display().to_string(),
                        branch: "robi/test".into(),
                        base: "0".repeat(40),
                        base_ref: "HEAD".into(),
                        state: worktree_state,
                        setup_phase: None,
                        message: None,
                        phase_started_at: None,
                        merge: None,
                        branch_source: Default::default(),
                    },
                )
                .await
                .unwrap();
        }
        session.id
    }

    async fn kinds(
        state: &AppState,
        workspace: robi_core::ids::WorkspaceId,
        session: Option<robi_core::ids::SessionId>,
        paths: &[&str],
    ) -> Result<Vec<String>, ServiceError> {
        let Json(resolved) = resolve_paths(
            State(state.clone()),
            Path(workspace.to_string()),
            Json(ResolvePaths {
                paths: paths.iter().map(|path| (*path).to_owned()).collect(),
                session_id: session.map(|id| id.to_string()),
            }),
        )
        .await?;
        Ok(resolved.paths.into_iter().map(|entry| entry.kind).collect())
    }

    #[tokio::test]
    async fn a_worktree_session_resolves_in_its_tree() {
        let state = state_with(Arc::new(RecordingRuntime::new())).await;
        let host = dir("host");
        std::fs::write(host.join("src/host_only.rs"), "").unwrap();
        let tree = dir("tree");
        std::fs::write(tree.join("src/tree_only.rs"), "").unwrap();
        let id = workspace(&state, &host).await;
        let session = session_in(&state, id, Some((&tree, WorktreeState::Ready))).await;
        assert_eq!(
            kinds(
                &state,
                id,
                Some(session),
                &["src/tree_only.rs", "src/host_only.rs"]
            )
            .await
            .unwrap(),
            vec!["file", "missing"]
        );
        assert_eq!(
            kinds(
                &state,
                id,
                None,
                &["src/tree_only.rs", "src/host_only.rs", "./src"]
            )
            .await
            .unwrap(),
            vec!["missing", "file", "dir"]
        );
    }

    #[tokio::test]
    async fn a_merged_or_missing_tree_resolves_in_the_host() {
        let state = state_with(Arc::new(RecordingRuntime::new())).await;
        let host = dir("host");
        std::fs::write(host.join("src/host_only.rs"), "").unwrap();
        let tree = dir("tree");
        let id = workspace(&state, &host).await;
        let merged = session_in(&state, id, Some((&tree, WorktreeState::Merged))).await;
        let gone = host.join("no-such-tree");
        let missing = session_in(&state, id, Some((&gone, WorktreeState::Ready))).await;
        for session in [merged, missing] {
            assert_eq!(
                kinds(&state, id, Some(session), &["src/host_only.rs"])
                    .await
                    .unwrap(),
                vec!["file"]
            );
        }
    }

    #[tokio::test]
    async fn a_session_from_another_workspace_is_not_found() {
        let state = state_with(Arc::new(RecordingRuntime::new())).await;
        let first = workspace(&state, &dir("a")).await;
        let second = workspace(&state, &dir("b")).await;
        let session = session_in(&state, second, None).await;
        let error = kinds(&state, first, Some(session), &["src"])
            .await
            .unwrap_err();
        assert!(matches!(error, ServiceError::NotFound(_)), "{error:?}");
    }

    #[tokio::test]
    async fn too_many_paths_are_refused() {
        let state = state_with(Arc::new(RecordingRuntime::new())).await;
        let id = workspace(&state, &dir("many")).await;
        let paths: Vec<&str> = std::iter::repeat_n("a", MAX_RESOLVE + 1).collect();
        let error = kinds(&state, id, None, &paths).await.unwrap_err();
        assert!(matches!(error, ServiceError::BadRequest(_)), "{error:?}");
    }

    #[test]
    fn the_editor_routes_are_documented() {
        let document = crate::web_api::openapi();
        for path in [
            "/api/v1/editors",
            "/api/v1/workspaces/{id}/open",
            "/api/v1/workspaces/{id}/reveal",
            "/api/v1/workspaces/{id}/paths/resolve",
        ] {
            assert!(document.paths.paths.contains_key(path), "{path}");
        }
    }
}
