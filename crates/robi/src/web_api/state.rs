use std::sync::Arc;

use crate::agent::providers::ImageStore;
use crate::domain::{
    chat_message::service::ChatMessageService,
    chat_session::{lease::Locks, service::ChatSessionService},
    events::EventBus,
    settings::SettingsService,
    workspace::service::WorkspaceService,
};

/// Services the handlers call. The pool and the agent factory stay in the
/// composition root. A session actor builds its own agent from that factory.
#[derive(Clone)]
pub struct AppState {
    pub workspace_service: Arc<WorkspaceService>,
    pub chat_session_service: Arc<ChatSessionService>,
    pub chat_message_service: Arc<ChatMessageService>,
    /// Session deletes and worktree removals running in the background.
    pub jobs: crate::agent::worktree::jobs::Jobs,
    pub settings_service: Arc<SettingsService>,
    pub event_bus: Arc<EventBus>,
    /// MCP client supervisor. Absent in tests that do not list servers.
    pub mcp: Option<Arc<crate::agent::mcp::McpHub>>,
    /// Capped streams for the shell card.
    pub originals: Arc<dyn crate::agent::compress::OriginalStore>,
    /// The stored bytes behind a user message's image attachments. Concrete so
    /// the ingestion handler can write new rows.
    pub image_source: Arc<dyn ImageStore>,
    /// Cross-process ownership of a session. A front end takes `Open` on the
    /// session it displays, which is what decides whether its blob file may be
    /// opened here at all.
    pub locks: Arc<dyn Locks>,
    /// The `[worktrees]` harness. Absent in tests that never open a table.
    pub worktrees: Option<Arc<crate::agent::worktree::Worktrees>>,
    /// Drafts commit messages for the commit and squash dialogs. Absent where
    /// there are no worktrees.
    pub commit_drafter: Option<Arc<crate::adapters::commit_message::CommitDrafter>>,
    /// Push and pull requests. `None` with no worktree harness.
    pub change_requests: Option<Arc<crate::agent::worktree::change_request::ChangeRequests>>,
    pub change_request_drafter:
        Option<Arc<crate::adapters::change_request::draft::ChangeRequestDrafter>>,
}
