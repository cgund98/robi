use async_trait::async_trait;
use chrono::{DateTime, Utc};
use robi_core::ids::SessionId;

use crate::domain::change_request::model::ChangeRequestRecord;
use crate::domain::error::ServiceError;

/// Persistence for change requests.
#[async_trait]
pub trait ChangeRequestRepository: Send + Sync {
    /// The session's most recent request, open or not. The window bar shows a
    /// merged one too, so the user can clean up.
    async fn latest_for(
        &self,
        session: SessionId,
    ) -> Result<Option<ChangeRequestRecord>, ServiceError>;

    /// Store a new request. A second open one for the session is
    /// [`ServiceError::Conflict`].
    async fn insert(&self, record: &ChangeRequestRecord) -> Result<(), ServiceError>;

    /// Write the forge's view back: title, state, target, and the sync time.
    async fn update(&self, record: &ChangeRequestRecord) -> Result<(), ServiceError>;

    /// Open requests whose session was used at or after `since`, for the poll.
    async fn open_since(
        &self,
        since: DateTime<Utc>,
    ) -> Result<Vec<ChangeRequestRecord>, ServiceError>;
}
