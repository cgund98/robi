//! The persistence port.
//!
//! Incremental `append`/`update` rather than one snapshot write per turn: a
//! snapshot store cannot express approving one call while another is still
//! pending, and it rewrites the whole transcript on every tool completion.

use async_trait::async_trait;

use crate::error::StoreError;
use crate::ids::{MessageId, SessionId, WorkspaceId};
use crate::message::Message;

#[async_trait]
pub trait MessageStore: Send + Sync {
    /// Open a session in a workspace.
    ///
    /// Sync because it allocates a session id and can be answered without I/O.
    fn create_session(&self, workspace: WorkspaceId) -> SessionId;

    /// Whether the store knows this session.
    fn has_session(&self, session: SessionId) -> bool;

    /// The whole transcript, in order.
    async fn messages(&self, session: SessionId) -> Result<Vec<Message>, StoreError>;

    /// One message in the session, looked up by id.
    ///
    /// `Ok(None)` means the session exists and the message does not.
    async fn message(
        &self,
        session: SessionId,
        id: MessageId,
    ) -> Result<Option<Message>, StoreError>;

    /// Add a message to the end of the transcript.
    async fn append(&self, session: SessionId, message: Message) -> Result<(), StoreError>;

    /// Replace the message with the same id.
    ///
    /// Used for status changes on an existing message: a tool call going from
    /// `pending` to `approved`, or gaining its result.
    async fn update(&self, session: SessionId, message: Message) -> Result<(), StoreError>;

    /// The whole transcript, with tool results left in the blob file.
    ///
    /// For a session another process has open: this process may read the chat
    /// database but must not open that session's blob file, so a result stays
    /// `None` and the caller renders a line saying so. The default is `messages`,
    /// which is right for a store that keeps results inline.
    async fn messages_without_results(
        &self,
        session: SessionId,
    ) -> Result<Vec<Message>, StoreError> {
        self.messages(session).await
    }

    /// Insert `messages`, in order, directly after the message `after`, and
    /// move every later message down. Atomic: an error leaves the transcript as
    /// it was.
    ///
    /// The loop uses this to put back a tool result message that a failed write
    /// or an exit left out, so the result sits next to its call even when a user
    /// message was appended after it. The default only handles `after` being
    /// the last message, which it does by appending; a store that can insert
    /// mid-transcript overrides it.
    async fn insert_after(
        &self,
        session: SessionId,
        after: MessageId,
        messages: Vec<Message>,
    ) -> Result<(), StoreError> {
        let transcript = self.messages(session).await?;
        if transcript.last().map(|message| message.id) != Some(after) {
            return Err(StoreError::Backend(format!(
                "this store cannot insert after message {after}, which is not the last"
            )));
        }
        for message in messages {
            self.append(session, message).await?;
        }
        Ok(())
    }

    /// Delete `delete` and insert `summary` before what remains, atomically.
    ///
    /// Compaction rewrites the transcript once, after the summary call has
    /// finished. An error leaves the transcript exactly as it was. The summary
    /// takes the front position, so a later transcript read starts with it.
    async fn replace_prefix(
        &self,
        session: SessionId,
        delete: &[MessageId],
        summary: Message,
    ) -> Result<(), StoreError>;
}
