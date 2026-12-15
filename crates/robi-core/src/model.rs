//! The model port and the delta vocabulary.
//!
//! The loop consumes a stream from the first milestone, even though no provider
//! streams behind it yet. Making the call blocking and changing it later would
//! touch every call site, and the delta stream is the contract a UI is built
//! against.

use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::ModelError;
use crate::ids::{MessageId, SessionId, ToolCallId};
use crate::message::{Message, Usage};
use crate::prompt::PromptSection;

/// One piece of a model turn, as it arrives.
///
/// `index` is stream-local: it locates a tool call while its arguments are still
/// arriving. Mapping an index to the provider-assigned call id is adapter work,
/// and the loop never sees an index.
#[derive(Debug, Clone, PartialEq)]
pub enum Delta {
    Text(String),
    Reasoning(String),
    ToolCallStart {
        index: usize,
        id: ToolCallId,
        name: String,
    },
    ToolCallArgs {
        index: usize,
        fragment: String,
    },
    ToolCallEnd {
        index: usize,
    },
    Usage(Usage),
    /// The adapter's assembled message. The loop stamps it with the stream's
    /// message id, so the transcript id and the delta events agree.
    ///
    /// Boxed for the reason `Event::MessageDelta`'s `delta` is: a `Message` is the
    /// largest payload in the loop, and carrying it inline would size every `Delta`
    /// to fit it. `Message` sits just under clippy's `large_enum_variant`
    /// threshold, so any field added to it is what turns this into an error —
    /// indirection here is what keeps a new `Message` field cheap.
    Finished(Box<Message>),
    Failed(ModelError),
}

/// A model turn in progress.
///
/// Carries the identity of the message it is assembling, so a delta event can
/// name its message before the finished message exists.
pub struct ModelStream {
    id: MessageId,
    rx: mpsc::Receiver<Delta>,
}

impl ModelStream {
    /// Wrap a delta channel, minting the id this turn's message will carry.
    pub fn new(rx: mpsc::Receiver<Delta>) -> Self {
        Self {
            id: MessageId::new(),
            rx,
        }
    }

    /// Wrap a delta channel with an id chosen by the caller.
    pub fn with_message_id(id: MessageId, rx: mpsc::Receiver<Delta>) -> Self {
        Self { id, rx }
    }

    /// The id the finished message will carry.
    pub fn message_id(&self) -> MessageId {
        self.id
    }

    /// The next delta, or `None` once the adapter stops sending.
    pub async fn next(&mut self) -> Option<Delta> {
        self.rx.recv().await
    }
}

impl From<mpsc::Receiver<Delta>> for ModelStream {
    fn from(rx: mpsc::Receiver<Delta>) -> Self {
        Self::new(rx)
    }
}

#[async_trait]
pub trait Model: Send + Sync {
    /// Start one model turn over the transcript.
    ///
    /// `session` identifies the conversation. The loop already holds it, and an
    /// adapter needs it for two things: a per-conversation routing hint, and
    /// picking a configured model per session. Treat it as opaque.
    async fn generate(
        &self,
        session: SessionId,
        transcript: &[Message],
        cancel: CancellationToken,
    ) -> Result<ModelStream, ModelError>;

    /// The model's advertised context window, when the provider states one.
    ///
    /// The loop reads this to decide whether a user turn should auto-compact.
    /// A model that cannot name a window keeps the default `None`, which never
    /// auto-compacts.
    fn context_window(&self) -> Option<u64> {
        None
    }

    /// The session's system prompt as it would be assembled now, by section.
    ///
    /// The loop compares this with what the transcript says the model was told,
    /// and records the difference. The default is empty, which records nothing:
    /// a model with one fixed prompt, such as a subagent's, needs no record.
    fn prompt_sections(&self) -> &[PromptSection] {
        &[]
    }
}

/// A model that always fails. Useful as a placeholder before M1.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnavailableModel;

#[async_trait]
impl Model for UnavailableModel {
    async fn generate(
        &self,
        _session: SessionId,
        _transcript: &[Message],
        _cancel: CancellationToken,
    ) -> Result<ModelStream, ModelError> {
        Err(ModelError::Provider(
            "no provider is configured; this build has no model adapter".to_owned(),
        ))
    }
}
