//! Naming a chat session from the message that found it unnamed.

use async_trait::async_trait;
use robi_core::ids::SessionId;

/// Names a chat session from the first message a send carries.
///
/// [`ChatMessageService`](crate::domain::chat_message::service::ChatMessageService)
/// spawns this and does not await it, so every failure is a log line rather than
/// a return value. The implementation writes through
/// [`ChatSessionService`](crate::domain::chat_session::service::ChatSessionService),
/// which publishes `robi.session.v1.updated` so both front ends pick the new
/// title up on the event stream.
#[async_trait]
pub trait SessionNamer: Send + Sync {
    /// Store a title built from `text` when `session` still has none.
    ///
    /// A session that is already named is left alone: the check is the row, not
    /// a first-message count, so a title set by a rename or an earlier attempt
    /// is never replaced.
    async fn name_from_message(&self, session: SessionId, text: String);
}
