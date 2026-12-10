use std::path::Path as FsPath;

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, put},
    Json, Router,
};
use chrono::{DateTime, Utc};
use robi_core::ids::WorkspaceId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    domain::{error::ServiceError, workspace::model::Workspace as DomainWorkspace},
    web_api::state::AppState,
};

pub fn router(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/workspaces",
            get(list_workspaces).post(create_workspace),
        )
        .route(
            "/api/v1/workspaces/{id}",
            get(get_workspace).delete(delete_workspace),
        )
        .route("/api/v1/workspaces/{id}/skills", get(list_skills))
        .route(
            "/api/v1/workspaces/{id}/mcp",
            get(list_mcp_servers).post(focus_mcp),
        )
        .route("/api/v1/workspaces/{id}/mcp/config", get(get_mcp_config))
        .route(
            "/api/v1/workspaces/{id}/mcp/trust",
            put(trust_mcp_project).delete(untrust_mcp_project),
        )
        .route("/api/v1/workspaces/{id}/file", get(read_workspace_file))
        .route(
            "/api/v1/workspaces/{id}/sandbox",
            get(get_workspace_sandbox),
        )
        .with_state(state)
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/workspaces",
    request_body = CreateWorkspace,
    responses(
        (status = 201, description = "Workspace created", body = Workspace),
        (status = 200, description = "Workspace already open for this root", body = Workspace)
    )
)]
pub async fn create_workspace(
    State(state): State<AppState>,
    Json(payload): Json<CreateWorkspace>,
) -> Result<(StatusCode, Json<Workspace>), ServiceError> {
    let opened = state
        .workspace_service
        .open_workspace(&payload.root)
        .await?;
    let status = if opened.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    tracing::info!(
        workspace = %opened.workspace.id,
        root = %opened.workspace.root,
        created = opened.created,
        "workspace opened"
    );
    Ok((status, Json(to_response(opened.workspace))))
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/workspaces",
    responses(
        (status = 200, description = "Workspaces listed", body = Vec<Workspace>)
    )
)]
pub async fn list_workspaces(
    State(state): State<AppState>,
) -> Result<Json<Vec<Workspace>>, ServiceError> {
    let workspaces = state.workspace_service.list_workspaces().await?;
    Ok(Json(workspaces.into_iter().map(to_response).collect()))
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/workspaces/{id}",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 200, description = "Workspace", body = Workspace)
    )
)]
pub async fn get_workspace(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Workspace>, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let workspace = state.workspace_service.get_workspace(id).await?;
    Ok(Json(to_response(workspace)))
}

#[axum::debug_handler]
#[utoipa::path(
    delete,
    path = "/api/v1/workspaces/{id}",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 204, description = "Workspace deleted")
    )
)]
pub async fn delete_workspace(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ServiceError> {
    let id = parse_workspace_id(&id)?;
    state.workspace_service.delete_workspace(id).await?;
    if let Some(mcp) = &state.mcp {
        mcp.close(id).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// What the new-chat sandbox menu shows.
///
/// `global` is the machine setting, `declared` what the workspace file asks for,
/// `granted` whether that declaration was approved, `intended` what a Default
/// session would run under, and `error` why the file could not be read. The list
/// route stays free of file reads, which is why this is its own question.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct WorkspaceSandboxBody {
    pub global: String,
    pub declared: Option<String>,
    pub granted: bool,
    pub intended: String,
    pub error: Option<String>,
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/workspaces/{id}/sandbox",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 200, description = "The sandbox a new session would use", body = WorkspaceSandboxBody)
    )
)]
pub async fn get_workspace_sandbox(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<WorkspaceSandboxBody>, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let workspace = state.workspace_service.get_workspace(id).await?;
    let root = std::path::PathBuf::from(&workspace.root);
    let root = root.canonicalize().unwrap_or(root);
    let settings = Some(state.settings_service.store.as_ref());
    let project_files_on = match settings {
        Some(settings) => settings
            .get(crate::domain::settings::keys::SANDBOX_PROJECT_FILES)
            .await
            .ok()
            .flatten()
            .is_some_and(|setting| {
                setting.value == crate::domain::settings::keys::PROJECT_FILES_ON
            }),
        None => false,
    };
    // `resolve` reads the workspace file on the blocking pool already.
    let resolved =
        crate::agent::sandbox::project_mechanism::resolve(settings, &root, project_files_on).await;
    Ok(Json(WorkspaceSandboxBody {
        global: resolved.global.as_str().to_owned(),
        declared: resolved
            .declared
            .map(|declared| declared.as_str().to_owned()),
        granted: resolved.granted,
        intended: resolved.intended().as_str().to_owned(),
        error: resolved.error,
    }))
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/workspaces/{id}/skills",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 200, description = "User-invocable skills", body = Vec<SkillEntry>)
    )
)]
pub async fn list_skills(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<SkillEntry>>, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let workspace = state.workspace_service.get_workspace(id).await?;
    let root = std::path::PathBuf::from(&workspace.root);
    let root = root.canonicalize().unwrap_or(root);
    let home = crate::adapters::settings::home_dir()
        .ok()
        .and_then(|dir| dir.parent().map(|parent| parent.to_path_buf()));
    // The scan walks the filesystem, so it goes off the async worker. The filter
    // for `user_invocable` is inside the lift: the terminal's `@` completion asks
    // the same question.
    let skills = crate::agent::blocking::call({
        let root = root.clone();
        let home = home.clone();
        move || crate::agent::skills::user_invocable(home.as_deref(), Some(&root))
    })
    .await
    // A join error is a panic inside the scan. Failing the request is honest;
    // answering with an empty list would say the workspace has no skills.
    .map_err(|_| ServiceError::Unknown)?;
    let skills = skills
        .into_iter()
        .map(|skill| {
            let scope = skill.scope_name().to_owned();
            SkillEntry {
                id: skill.id,
                label: skill.label,
                description: skill.description,
                scope,
                model_invocable: skill.model_invocable,
                path: skill.directory.display().to_string(),
            }
        })
        .collect();
    Ok(Json(skills))
}

fn to_response(workspace: DomainWorkspace) -> Workspace {
    Workspace {
        id: workspace.id.to_string(),
        name: workspace.name,
        root: workspace.root,
        created_at: rfc3339(workspace.created_at),
    }
}

#[axum::debug_handler]
#[utoipa::path(
    post,
    path = "/api/v1/workspaces/{id}/mcp",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 204, description = "This workspace's MCP servers are starting; other workspaces are closed")
    )
)]
pub async fn focus_mcp(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<StatusCode, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let workspace = state.workspace_service.get_workspace(id).await?;
    let Some(mcp) = &state.mcp else {
        return Ok(StatusCode::NO_CONTENT);
    };
    let root = std::path::PathBuf::from(&workspace.root);
    let root = root.canonicalize().unwrap_or(root);
    let opener = mcp.opener();
    mcp.focus(id, &root, workspace.mcp_project_sha256.as_deref(), &opener)
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/workspaces/{id}/mcp",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 200, description = "Configured MCP servers and connection status", body = Vec<McpServer>)
    )
)]
pub async fn list_mcp_servers(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<McpServer>>, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let workspace = state.workspace_service.get_workspace(id).await?;
    let Some(mcp) = &state.mcp else {
        return Ok(Json(Vec::new()));
    };
    let root = std::path::PathBuf::from(&workspace.root);
    let root = root.canonicalize().unwrap_or(root);
    let rows = mcp
        .status(id, &root, workspace.mcp_project_sha256.as_deref())
        .await;
    Ok(Json(
        rows.into_iter()
            .map(|row| McpServer {
                id: row.id,
                status: row.status,
                title: row.title,
                icon: row.icon,
                tool_count: row.tool_count,
            })
            .collect(),
    ))
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/workspaces/{id}/mcp/config",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 200, description = "MCP JSON files as stored on disk", body = McpConfig)
    )
)]
pub async fn get_mcp_config(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<McpConfig>, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let workspace = state.workspace_service.get_workspace(id).await?;
    let Some(mcp) = &state.mcp else {
        return Ok(Json(McpConfig {
            user_path: String::new(),
            user_text: None,
            project_path: String::new(),
            project_text: None,
            project_enabled: false,
        }));
    };
    let root = std::path::PathBuf::from(&workspace.root);
    let hash = workspace.mcp_project_sha256.clone();
    let mcp = mcp.clone();
    let files = crate::agent::blocking::call(move || {
        let root = root.canonicalize().unwrap_or(root);
        mcp.config_files(&root, hash.as_deref())
    })
    .await
    .map_err(ServiceError::BadRequest)?;
    Ok(Json(McpConfig {
        user_path: files.user_path,
        user_text: files.user_text,
        project_path: files.project_path,
        project_text: files.project_text,
        project_enabled: files.project_enabled,
    }))
}

#[axum::debug_handler]
#[utoipa::path(
    put,
    path = "/api/v1/workspaces/{id}/mcp/trust",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 200, description = "The project file's current bytes are now trusted", body = McpConfig),
        (status = 400, description = "This workspace has no project config file")
    )
)]
pub async fn trust_mcp_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<McpConfig>, ServiceError> {
    set_project_trust(state, id, true).await
}

#[axum::debug_handler]
#[utoipa::path(
    delete,
    path = "/api/v1/workspaces/{id}/mcp/trust",
    params(("id" = String, Path, description = "Workspace id")),
    responses(
        (status = 200, description = "The project file's servers are off until trusted again", body = McpConfig)
    )
)]
pub async fn untrust_mcp_project(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<McpConfig>, ServiceError> {
    set_project_trust(state, id, false).await
}

/// Store or clear the project hash, then answer with the files as they now stand.
async fn set_project_trust(
    state: AppState,
    id: String,
    enable: bool,
) -> Result<Json<McpConfig>, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let mcp = state.mcp.clone().ok_or(ServiceError::Unknown)?;
    crate::agent::mcp::set_project_trust(&state.workspace_service, id, enable)
        .await
        .map_err(ServiceError::BadRequest)?;
    // The rows this workspace's servers started from are stale, so a surface
    // that re-focuses gets the new set. A failure closes the servers until the
    // next focus, which is the same state as a config it cannot read.
    if !enable {
        mcp.close(id).await;
    }
    let workspace = state.workspace_service.get_workspace(id).await?;
    let root = std::path::PathBuf::from(&workspace.root);
    let hash = workspace.mcp_project_sha256.clone();
    let files = crate::agent::blocking::call(move || {
        let root = root.canonicalize().unwrap_or(root);
        mcp.config_files(&root, hash.as_deref())
    })
    .await
    .map_err(ServiceError::BadRequest)?;
    Ok(Json(McpConfig {
        user_path: files.user_path,
        user_text: files.user_text,
        project_path: files.project_path,
        project_text: files.project_text,
        project_enabled: files.project_enabled,
    }))
}

pub(crate) fn parse_workspace_id(value: &str) -> Result<WorkspaceId, ServiceError> {
    Uuid::parse_str(value)
        .map(WorkspaceId::from_uuid)
        .map_err(|_| ServiceError::BadRequest("id must be a UUID".to_string()))
}

fn rfc3339(timestamp: DateTime<Utc>) -> String {
    timestamp.to_rfc3339()
}

#[derive(Debug, Deserialize)]
pub struct PathQuery {
    /// Root-relative path. `..` and a path that resolves outside the root are refused.
    pub path: String,
    /// The session whose root the path is in: its worktree while that is on
    /// disk, else the workspace root. Absent is the workspace root.
    #[serde(default)]
    pub session_id: Option<String>,
}

/// UTF-8 text the file viewer can show. Larger files are refused.
const MAX_VIEW_BYTES: u64 = 1024 * 1024;

/// The text of one file inside the workspace.
#[derive(Serialize, utoipa::ToSchema)]
pub struct WorkspaceFile {
    pub path: String,
    pub content: String,
}

#[axum::debug_handler]
#[utoipa::path(
    get,
    path = "/api/v1/workspaces/{id}/file",
    params(
        ("id" = String, Path, description = "Workspace id"),
        ("path" = String, Query, description = "Root-relative path. A path that leaves the root is 400."),
        ("session_id" = Option<String>, Query, description = "Read from this session's worktree while it is on disk")
    ),
    responses(
        (status = 200, description = "UTF-8 text of the file", body = WorkspaceFile)
    )
)]
pub async fn read_workspace_file(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<PathQuery>,
) -> Result<Json<WorkspaceFile>, ServiceError> {
    let id = parse_workspace_id(&id)?;
    let root = super::editor::root_for(&state, id, query.session_id.as_deref()).await?;
    let relative = query.path.trim().to_owned();
    let path = relative.clone();
    let content = crate::agent::blocking::call(move || read_inside(&root, &relative))
        .await
        .map_err(ServiceError::BadRequest)??;
    Ok(Json(WorkspaceFile { path, content }))
}

/// Read `relative` when it is a UTF-8 file under `root` no larger than [`MAX_VIEW_BYTES`].
fn read_inside(root: &FsPath, relative: &str) -> Result<String, ServiceError> {
    let absolute = crate::agent::workspace::absolute_inside(root, relative)?;
    let meta = std::fs::metadata(&absolute)
        .map_err(|_| ServiceError::NotFound(relative.trim().to_owned()))?;
    if !meta.is_file() {
        return Err(ServiceError::BadRequest("path is not a file".into()));
    }
    if meta.len() > MAX_VIEW_BYTES {
        return Err(ServiceError::BadRequest("file is larger than 1 MiB".into()));
    }
    let bytes =
        std::fs::read(&absolute).map_err(|_| ServiceError::NotFound(relative.trim().to_owned()))?;
    String::from_utf8(bytes).map_err(|_| ServiceError::BadRequest("file is not UTF-8".into()))
}

#[derive(Deserialize, utoipa::ToSchema)]
pub struct CreateWorkspace {
    /// Absolute or relative directory. Stored as its canonical path.
    pub root: String,
}

/// The MCP JSON files for one workspace. Text is the file on disk. Secrets are not resolved.
#[derive(Serialize, utoipa::ToSchema)]
pub struct McpConfig {
    pub user_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_text: Option<String>,
    pub project_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_text: Option<String>,
    /// True when the stored project hash matches the file's current bytes.
    pub project_enabled: bool,
}

/// One MCP server this workspace is configured to use. Header and env values are omitted.
#[derive(Serialize, utoipa::ToSchema)]
pub struct McpServer {
    pub id: String,
    /// `disconnected`, `starting`, `connected`, or `failed`.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// `https` URL or `data:image` URI from the server handshake.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub tool_count: u32,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct SkillEntry {
    pub id: String,
    pub label: String,
    pub description: String,
    /// `user` or `project`.
    pub scope: String,
    pub model_invocable: bool,
    pub path: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub root: String,
    pub created_at: String,
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use super::read_inside;

    /// The route under test reads no runtime, so this is only here to fill the
    /// shared `AppState`.
    struct NoRuntime;

    #[async_trait::async_trait]
    impl crate::domain::chat_message::runtime::ChatRuntime for NoRuntime {
        async fn submit(
            &self,
            _session: robi_core::ids::SessionId,
            _instruction: String,
            _images: Vec<robi_core::message::ImageAttachment>,
            _files: Vec<robi_core::message::FileAttachment>,
        ) -> Result<
            crate::domain::chat_message::runtime::SubmitOutcome,
            crate::domain::error::ServiceError,
        > {
            Ok(crate::domain::chat_message::runtime::SubmitOutcome::Accepted)
        }

        async fn running_session_ids(&self) -> Vec<robi_core::ids::SessionId> {
            Vec::new()
        }

        async fn decide(
            &self,
            _session: robi_core::ids::SessionId,
            _call: robi_core::ids::ToolCallId,
            _reject: Option<String>,
        ) -> Result<(), crate::domain::error::ServiceError> {
            Ok(())
        }

        async fn stop(
            &self,
            _session: robi_core::ids::SessionId,
        ) -> Result<(), crate::domain::error::ServiceError> {
            Ok(())
        }

        async fn compact(
            &self,
            _session: robi_core::ids::SessionId,
        ) -> Result<(), crate::domain::error::ServiceError> {
            Ok(())
        }
    }

    fn workspace() -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("robi-abs-{}-{}", std::process::id(), unique()));
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src").join("main.rs"), "fn main() {}").unwrap();
        root.canonicalize().unwrap()
    }

    fn unique() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }

    #[tokio::test]
    async fn the_sandbox_route_names_the_setting_and_the_declaration() {
        use axum::extract::{Path, State};
        use axum::Json;

        use crate::domain::settings::keys;

        let root = workspace();
        std::fs::create_dir_all(root.join(".robi")).unwrap();
        std::fs::write(
            root.join(".robi/sandbox.toml"),
            "mechanism = \"container\"\n",
        )
        .unwrap();
        let state = crate::web_api::chat_session::tests::state_with(Arc::new(NoRuntime)).await;
        let workspace = state
            .workspace_service
            .open_workspace(root.to_str().unwrap())
            .await
            .unwrap();
        let id = workspace.workspace.id.to_string();
        state
            .settings_service
            .store
            .set(keys::SANDBOX_MECHANISM, "os".to_owned(), false)
            .await
            .unwrap();
        state
            .settings_service
            .store
            .set(
                keys::SANDBOX_PROJECT_FILES,
                keys::PROJECT_FILES_ON.to_owned(),
                false,
            )
            .await
            .unwrap();

        let Json(body) = super::get_workspace_sandbox(State(state.clone()), Path(id))
            .await
            .unwrap();
        assert_eq!(body.global, "os");
        assert_eq!(body.declared.as_deref(), Some("container"));
        assert!(!body.granted, "the declaration has not been approved");
        assert_eq!(body.intended, "container", "what a new session would pick");
        assert_eq!(body.error, None);

        // With project files off the file is not read at all.
        state
            .settings_service
            .store
            .set(keys::SANDBOX_PROJECT_FILES, "off".to_owned(), false)
            .await
            .unwrap();
        let workspace = state
            .workspace_service
            .open_workspace(root.to_str().unwrap())
            .await
            .unwrap();
        let Json(body) =
            super::get_workspace_sandbox(State(state), Path(workspace.workspace.id.to_string()))
                .await
                .unwrap();
        assert_eq!(body.declared, None);
        assert_eq!(body.intended, "os");
    }

    #[test]
    fn the_trust_route_is_documented_with_both_methods() {
        let document = crate::web_api::openapi();
        let path = document
            .paths
            .paths
            .get("/api/v1/workspaces/{id}/mcp/trust")
            .expect("the trust path is in the document");
        assert!(path.put.is_some(), "PUT trusts the file");
        assert!(path.delete.is_some(), "DELETE turns it off");
    }

    #[test]
    fn a_file_inside_the_workspace_is_read() {
        let root = workspace();
        let content = read_inside(&root, "src/main.rs").unwrap();
        assert_eq!(content, "fn main() {}");
    }
}
