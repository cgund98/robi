//! The glue the API routes and the terminal share to open a path: which root,
//! and which editor.

use std::path::PathBuf;
use std::sync::Arc;

use robi_core::ids::{SessionId, WorkspaceId};

use super::editors::{self, Detected};
use crate::domain::chat_session::service::ChatSessionService;
use crate::domain::error::ServiceError;
use crate::domain::settings::editor::{self, Choice};
use crate::domain::settings::{keys, SettingsService};
use crate::domain::workspace::service::WorkspaceService;

/// The folder a session's paths resolve in.
///
/// With no session, the workspace root. With one, its worktree while that is on
/// disk, and the workspace root once it is merged, removed, or missing
/// ([`crate::agent::worktree::existing_session_root`]). A session from another
/// workspace is `NotFound`.
pub async fn root_for(
    workspaces: &WorkspaceService,
    sessions: &ChatSessionService,
    workspace: WorkspaceId,
    session: Option<SessionId>,
) -> Result<PathBuf, ServiceError> {
    let row = workspaces.get_workspace(workspace).await?;
    let workspace_root = PathBuf::from(&row.root);
    let Some(session) = session else {
        return Ok(workspace_root);
    };
    let chat = sessions.get_chat_session(session).await?;
    if chat.workspace_id != workspace {
        return Err(ServiceError::NotFound(session.to_string()));
    }
    crate::agent::blocking::call(move || {
        crate::agent::worktree::existing_session_root(chat.worktree.as_ref(), &workspace_root)
    })
    .await
    .map_err(ServiceError::BadRequest)
}

/// The detected editors and the choice for one open. `requested` overrides
/// the `editor` setting for this open only.
pub async fn choose(
    settings: &SettingsService,
    requested: Option<&str>,
) -> Result<(Choice, Arc<Vec<Detected>>), ServiceError> {
    let detected = crate::agent::blocking::call(editors::detected)
        .await
        .map_err(ServiceError::BadRequest)?;
    let ids = editors::ids(&detected);
    let template = settings.get(keys::FILE_OPEN_COMMAND).await?.value;
    let choice = match requested.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => editor::resolve_override(id, template.as_deref(), &ids)
            .map_err(ServiceError::BadRequest)?,
        None => {
            let configured = settings.get(keys::EDITOR).await?.value;
            editor::resolve(configured.as_deref(), template.as_deref(), &ids)
        }
    };
    Ok((choice, detected))
}
