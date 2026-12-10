//! Ask the model for a chat session title without writing that call into the transcript.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use robi_core::ids::SessionId;
use robi_core::message::{Message, Role};
use robi_core::model::{Delta, Model};
use robi_core::store::MessageStore;
use tokio_util::sync::CancellationToken;

use crate::adapters::model_source::ModelSource;
use crate::domain::chat_session::{
    naming::SessionNamer, normalize_generated_title, service::ChatSessionService,
};

const EXCERPT_CHARS: usize = 1_500;

/// How long a naming call may take.
///
/// Nothing awaits the task that runs it, so a provider that stops answering
/// would hold the task forever. On expiry the title stays null and the post-turn
/// task tries again.
pub const TITLE_TIMEOUT: Duration = Duration::from_secs(15);

/// Name a session from the message that found it unnamed.
///
/// Reads the row first, so a title the API or a rename stored in the meantime is
/// left alone. The model comes from [`ModelSource::default_model`], not from the
/// session's own mode or override.
pub struct SessionTitler {
    pub models: Arc<dyn ModelSource>,
    pub sessions: Arc<ChatSessionService>,
    pub worktrees: Option<Arc<crate::agent::worktree::Worktrees>>,
}

#[async_trait]
impl SessionNamer for SessionTitler {
    async fn name_from_message(&self, session: SessionId, text: String) {
        if text.trim().is_empty() {
            return;
        }
        let current = match self.sessions.get_chat_session(session).await {
            Ok(current) => current,
            Err(error) => {
                tracing::warn!(%session, %error, "session title skipped");
                return;
            }
        };
        if current.title.is_some() {
            return;
        }

        let model = match self.models.default_model().await {
            Ok(model) => model,
            Err(error) => {
                tracing::warn!(%session, %error, "session title skipped: no default model");
                return;
            }
        };

        let Some(title) = ask_title(model.as_ref(), &text).await else {
            return;
        };

        match self
            .sessions
            .set_title_if_unset(session, title.clone())
            .await
        {
            Ok(Some(_)) => {
                tracing::info!(%session, %title, "session title stored from the first message");
                // The branch carries the ticket name from now on. Once only: a
                // later rename of the title does not rename the branch again.
                if let Some(worktrees) = &self.worktrees {
                    worktrees.rename_branch(session, &title).await;
                }
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(%session, %error, "session title was not stored");
            }
        }
    }
}

/// After a completed turn, name the session when its title is still null.
///
/// The fallback for a naming call that the first message could not make: it had
/// no text, the model failed, or the timeout expired. The model call uses a fresh
/// session id so it does not join the chat's provider conversation. The prompt and
/// the reply are not appended.
pub async fn title_completed_turn(
    session: SessionId,
    model: Arc<dyn Model>,
    store: Arc<dyn MessageStore>,
    sessions: Arc<ChatSessionService>,
    worktrees: Option<Arc<crate::agent::worktree::Worktrees>>,
) {
    let current = match sessions.get_chat_session(session).await {
        Ok(session) => session,
        Err(error) => {
            tracing::warn!(%session, %error, "session title skipped");
            return;
        }
    };
    if current.title.is_some() {
        return;
    }

    let messages = match store.messages(session).await {
        Ok(messages) => messages,
        Err(error) => {
            tracing::warn!(%session, %error, "session title skipped");
            return;
        }
    };

    let Some(title) = estimate_session_title(model.as_ref(), &messages).await else {
        return;
    };

    match sessions.set_title_if_unset(session, title.clone()).await {
        Ok(Some(_)) => {
            tracing::info!(%session, %title, "session title stored");
            // The branch carries the ticket name from now on. Once only: a later
            // rename of the title does not rename the branch again.
            if let Some(worktrees) = worktrees {
                worktrees.rename_branch(session, &title).await;
            }
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(%session, %error, "session title was not stored");
        }
    }
}

/// One model reply, reduced to a title, from the first user text in a transcript.
///
/// The first message is the one the session was started with, so a later turn
/// does not rename the session after something it only just mentioned.
pub async fn estimate_session_title(model: &dyn Model, transcript: &[Message]) -> Option<String> {
    let text = transcript
        .iter()
        .find(|message| message.role == Role::User && !message.content.trim().is_empty())?
        .content
        .as_str();
    ask_title(model, text).await
}

/// One model reply, reduced to a title, from the text of one message.
///
/// `None` when the call fails, does not answer inside [`TITLE_TIMEOUT`], or the
/// reply is empty.
pub async fn ask_title(model: &dyn Model, text: &str) -> Option<String> {
    ask_title_within(model, text, TITLE_TIMEOUT).await
}

/// [`ask_title`] with the limit supplied, so a test does not wait 15 seconds.
async fn ask_title_within(model: &dyn Model, text: &str, limit: Duration) -> Option<String> {
    match tokio::time::timeout(limit, ask(model, text)).await {
        Ok(title) => title,
        Err(_) => {
            tracing::warn!("session title estimate timed out");
            None
        }
    }
}

async fn ask(model: &dyn Model, text: &str) -> Option<String> {
    let request = title_request(text);
    let mut stream = match model
        .generate(
            SessionId::new(),
            std::slice::from_ref(&request),
            CancellationToken::new(),
        )
        .await
    {
        Ok(stream) => stream,
        Err(error) => {
            tracing::warn!(%error, "session title estimate failed");
            return None;
        }
    };

    let mut text = String::new();
    while let Some(delta) = stream.next().await {
        match delta {
            Delta::Text(chunk) => text.push_str(&chunk),
            Delta::Finished(message) => {
                text = message.content;
                break;
            }
            Delta::Failed(error) => {
                tracing::warn!(%error, "session title estimate failed");
                return None;
            }
            _ => {}
        }
    }
    normalize_generated_title(&text)
}

/// The naming instruction plus the user's own words.
///
/// Only the user text: the point of naming at send time is that no assistant
/// reply exists yet.
fn title_request(text: &str) -> Message {
    let mut body = String::from(
        "Name this conversation for a sidebar. Reply with a title of at most six words and nothing else.\n\nUser: ",
    );
    body.push_str(&excerpt(text));
    Message::user(body)
}

fn excerpt(text: &str) -> String {
    text.chars().take(EXCERPT_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use robi_core::error::ModelError;
    use robi_core::model::ModelStream;
    use tokio::sync::mpsc;

    use super::*;
    use crate::adapters::{
        chat_session::repo::SqliteChatSessionRepository, sqlite,
        workspace::repo::SqliteWorkspaceRepository,
    };
    use crate::domain::chat_session::{
        lease::MemoryLocks, model::CreateChatSessionCommand, naming::SessionNamer,
    };
    use crate::domain::events::EventBus;
    use crate::domain::workspace::service::WorkspaceService;

    struct ScriptModel {
        reply: Mutex<String>,
        seen: Mutex<Vec<String>>,
    }

    impl ScriptModel {
        fn new(reply: &str) -> Self {
            Self {
                reply: Mutex::new(reply.to_owned()),
                seen: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl Model for ScriptModel {
        async fn generate(
            &self,
            _session: SessionId,
            transcript: &[Message],
            _cancel: CancellationToken,
        ) -> Result<ModelStream, ModelError> {
            let prompt = transcript
                .iter()
                .map(|message| message.content.clone())
                .collect::<Vec<_>>()
                .join("\n");
            self.seen.lock().expect("seen").push(prompt);
            let (tx, rx) = mpsc::channel(1);
            let reply = self.reply.lock().expect("reply").clone();
            let _ = tx
                .send(Delta::Finished(Box::new(Message::assistant(reply))))
                .await;
            Ok(ModelStream::new(rx))
        }
    }

    /// Never answers, so only the timeout ends the call.
    struct SilentModel;

    #[async_trait]
    impl Model for SilentModel {
        async fn generate(
            &self,
            _session: SessionId,
            _transcript: &[Message],
            _cancel: CancellationToken,
        ) -> Result<ModelStream, ModelError> {
            let (tx, rx) = mpsc::channel(1);
            // Held open, so the stream does not close either.
            std::mem::forget(tx);
            Ok(ModelStream::new(rx))
        }
    }

    #[tokio::test]
    async fn the_prompt_carries_the_user_text_and_no_assistant_line() {
        let model = ScriptModel::new("\"Parser cleanup.\"");
        let title = ask_title(&model, "rename the parser").await.unwrap();
        assert_eq!(title, "Parser cleanup");

        let seen = model.seen.lock().expect("seen");
        assert_eq!(seen.len(), 1);
        assert!(seen[0].contains("User: rename the parser"));
        assert!(
            !seen[0].contains("Assistant:"),
            "a send-time title has no reply to read: {}",
            seen[0]
        );
    }

    #[tokio::test]
    async fn the_first_user_message_names_the_session() {
        let model = ScriptModel::new("Parser cleanup");
        let transcript = vec![
            Message::user("rename the parser"),
            Message::assistant("done"),
            Message::user("now something else entirely"),
        ];
        let title = estimate_session_title(&model, &transcript).await.unwrap();
        assert_eq!(title, "Parser cleanup");
        let seen = model.seen.lock().expect("seen");
        assert!(seen[0].contains("rename the parser"));
        assert!(!seen[0].contains("something else"));
    }

    #[tokio::test]
    async fn a_transcript_with_no_user_text_asks_nothing() {
        let model = ScriptModel::new("unused");
        assert!(estimate_session_title(&model, &[]).await.is_none());
        assert!(estimate_session_title(&model, &[Message::user("   ")])
            .await
            .is_none());
        assert!(model.seen.lock().expect("seen").is_empty());
    }

    #[tokio::test]
    async fn a_model_that_does_not_answer_is_given_up_on() {
        let started = std::time::Instant::now();
        let title = ask_title_within(&SilentModel, "hello", Duration::from_millis(50)).await;
        assert_eq!(title, None);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the call returns when the limit is up"
        );
    }

    /// A session service over an in-memory database, with the bus wired, which is
    /// what makes the stored title reachable by both front ends.
    async fn named_setup() -> (
        Arc<ChatSessionService>,
        Arc<EventBus>,
        SessionId,
        std::path::PathBuf,
    ) {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("title-tests")
            .join(uuid::Uuid::now_v7().simple().to_string());
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let url = format!(
            "sqlite://file:robi-title-{}?mode=memory&cache=shared",
            uuid::Uuid::now_v7().simple()
        );
        let pool = Arc::new(sqlite::init_pool(&url).await.unwrap());
        let workspaces: Arc<dyn crate::domain::workspace::repo::WorkspaceRepository> =
            Arc::new(SqliteWorkspaceRepository::new(Arc::clone(&pool)));
        let opened = WorkspaceService {
            repository: Arc::clone(&workspaces),
            asset_cleaner: None,
        }
        .open_workspace(root.to_str().unwrap())
        .await
        .unwrap();
        let bus = Arc::new(EventBus::new());
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(SqliteChatSessionRepository::new(Arc::clone(&pool))),
            workspaces,
            events: Some(Arc::clone(&bus)),
            session_cleaner: None,
        });
        let chat = sessions
            .create_chat_session(CreateChatSessionCommand {
                workspace_id: opened.workspace.id,
                title: None,
                mode: crate::domain::chat_session::model::AgentMode::Agent,
                model_config: Default::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();
        (sessions, bus, chat.id, root)
    }

    #[tokio::test]
    async fn a_first_message_stores_the_title_and_announces_it() {
        let (sessions, bus, session, _root) = named_setup().await;
        let mut subscription = bus.subscribe();
        let titler = SessionTitler {
            models: Arc::new(crate::adapters::model_source::FixedModelSource::new(
                Arc::new(ScriptModel::new("\"Parser cleanup.\"")),
            )),
            sessions: Arc::clone(&sessions),
            worktrees: None,
        };

        titler
            .name_from_message(session, "rename the parser".into())
            .await;

        let stored = sessions.get_chat_session(session).await.unwrap();
        assert_eq!(stored.title.as_deref(), Some("Parser cleanup"));

        let envelope = tokio::time::timeout(Duration::from_secs(5), subscription.recv())
            .await
            .expect("a frame")
            .expect("an envelope");
        assert_eq!(envelope.event_type, crate::domain::events::SESSION_UPDATED);
        assert_eq!(envelope.subject, session.to_string());
        assert_eq!(envelope.data["title"], "Parser cleanup");
    }

    #[tokio::test]
    async fn a_named_session_is_not_asked_again() {
        let (sessions, _bus, session, _root) = named_setup().await;
        sessions
            .set_title_if_unset(session, "Kept".into())
            .await
            .unwrap();
        let model = Arc::new(ScriptModel::new("ignored"));
        let titler = SessionTitler {
            models: Arc::new(crate::adapters::model_source::FixedModelSource::new(
                Arc::clone(&model) as Arc<dyn Model>,
            )),
            sessions: Arc::clone(&sessions),
            worktrees: None,
        };

        titler.name_from_message(session, "hello".into()).await;

        assert_eq!(
            sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .title
                .as_deref(),
            Some("Kept")
        );
        assert!(model.seen.lock().expect("seen").is_empty());
    }
}
