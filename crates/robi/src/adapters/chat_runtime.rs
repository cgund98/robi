//! One actor per chat session.
//!
//! The runtime stores the pieces an [`Agent`] is built from. Each actor
//! constructs its own agent when it starts and drops it when the session goes
//! idle. A newer instruction cancels the in-flight turn and replaces any
//! instruction that has not started.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use robi_core::agent::Agent;
use robi_core::config::LoopConfig;
use robi_core::error::TurnOutcome;
use robi_core::event::EventSink;
use robi_core::ids::{SessionId, ToolCallId};
use robi_core::model::Model;
use robi_core::store::MessageStore;
use robi_core::tool::ToolRegistry;
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;

use crate::{
    adapters::{model_source::ModelSource, session_title::title_completed_turn},
    domain::{
        chat_message::runtime::{ChatRuntime, SubmitOutcome},
        chat_session::{
            lease::{LeaseGuard, Locks, Resource, Scope},
            model::{AgentMode, ModeOverride, TurnDisplay},
            service::ChatSessionService,
        },
        error::ServiceError,
        events::EventBus,
        settings::store::SettingsStore,
    },
};

/// What one actor holds: its tools, the directory the model is told about, the
/// session's sandbox, its mode, and its model choice.
type SessionRegistry = (
    Arc<ToolRegistry>,
    Option<std::path::PathBuf>,
    Option<crate::domain::settings::Mechanism>,
    AgentMode,
    ModeOverride,
);

/// Process-wide pieces a session actor needs. The agent is not one of them.
///
/// `models` is read when an actor starts. A turn that is already running keeps
/// the model that actor was built with.
pub struct AgentFactory {
    pub store: Arc<dyn MessageStore>,
    pub events: Arc<dyn EventSink>,
    pub models: Arc<dyn ModelSource>,
    pub tools: Arc<ToolRegistry>,
    pub config: LoopConfig,
    /// Chat session rows. Absent in tests that do not name sessions.
    pub sessions: Option<Arc<ChatSessionService>>,
    /// Cross-process ownership. A turn cannot start on a session another process
    /// is driving.
    pub locks: Arc<dyn Locks>,
    /// Brave, or a fake in tests. `web_search` calls this.
    pub search: Arc<dyn crate::agent::web::SearchEngine>,
    /// Publishes `robi.session.v1.updated` after a title is stored. Absent when
    /// there is no bus.
    pub bus: Option<Arc<EventBus>>,
    /// Global settings. Absent in tests, which leave language-server tools on.
    pub settings: Option<Arc<dyn SettingsStore>>,
    /// MCP host. Absent in tests. Agent mode attaches its tools before the model runs.
    pub mcp: Option<Arc<crate::agent::mcp::McpHub>>,
    /// Capped shell streams. Absent in tests that do not compress.
    pub originals: Option<Arc<dyn crate::agent::compress::OriginalStore>>,
    /// The `[worktrees]` harness. Absent in tests, and in a process that never
    /// reads a workspace table.
    pub worktrees: Option<Arc<crate::agent::worktree::Worktrees>>,
}

/// What one session actor is built from: the model and registry it drives, and the
/// mode its turns are stamped with.
///
/// A bundle rather than three parameters, because the three always travel together
/// and every `start_*` and `spawn_actor` would otherwise take each of them.
struct Actor {
    model: Arc<dyn Model>,
    tools: Arc<ToolRegistry>,
    mode: AgentMode,
}

impl AgentFactory {
    /// The session's model, with its `<git>` prompt block when it works in a
    /// worktree.
    async fn session_model(
        &self,
        session: SessionId,
        tools: Arc<ToolRegistry>,
        workspace: Option<std::path::PathBuf>,
        mechanism: Option<crate::domain::settings::Mechanism>,
        mode: AgentMode,
        choice: ModeOverride,
    ) -> Result<Arc<dyn Model>, ServiceError> {
        let git = match &self.worktrees {
            Some(worktrees) => worktrees.prompt_block(session).await,
            None => None,
        };
        self.models
            .session_model(git, tools, workspace, mechanism, mode, choice)
            .await
    }

    fn build(
        &self,
        session: SessionId,
        model: Arc<dyn Model>,
        tools: Arc<ToolRegistry>,
        max_iterations: u32,
        mode: AgentMode,
    ) -> Agent {
        // The mode is stamped on each turn's user message, so a front end can
        // colour a turn by the mode that produced it after the session has moved
        // on. The loop never reads it back.
        let agent = Agent::new(
            Arc::clone(&self.store),
            Arc::clone(&self.events),
            model,
            tools,
            self.config.with_max_iterations(max_iterations),
        )
        .with_mode_label(mode.as_str());
        match &self.originals {
            Some(store) => agent.with_compressor(Arc::new(
                crate::agent::compress::ShellCompressor::new(Arc::clone(store), session),
            )),
            None => agent,
        }
        .with_optional_compactor(
            self.compactor(session)
                .map(|compactor| compactor as Arc<dyn robi_core::compact::Compactor>),
        )
    }

    /// Build the session's compactor. `None` when the factory has no session
    /// repository or event bus (tests that do not compact).
    pub fn compactor(
        &self,
        session: SessionId,
    ) -> Option<Arc<crate::agent::compact::SessionCompactor>> {
        let sessions = self.sessions.clone()?;
        let bus = self.bus.clone()?;
        let models = Arc::new(crate::agent::tools::SessionChildModels {
            session_id: session,
            sessions,
            models: Arc::clone(&self.models),
        });
        Some(Arc::new(crate::agent::compact::SessionCompactor::new(
            session,
            Arc::clone(&self.store),
            Arc::clone(&self.events),
            bus,
            models,
        )))
    }

    /// The tools this session's actor will run.
    ///
    /// A factory without chat session rows keeps the registry it was given.
    /// Otherwise the actor gets the read tools closed over this session.
    async fn session_registry(&self, session: SessionId) -> Result<SessionRegistry, ServiceError> {
        let Some(sessions) = &self.sessions else {
            return Ok((
                Arc::clone(&self.tools),
                None,
                None,
                AgentMode::Agent,
                ModeOverride::default(),
            ));
        };
        let chat = sessions.get_chat_session(session).await?;
        let mechanism = self.mechanism_for(&chat).await;
        // A container or microVM mounts nothing from the host outside the tree,
        // so its session gets no path grants.
        let isolated = matches!(
            mechanism,
            Some(
                crate::domain::settings::Mechanism::Container
                    | crate::domain::settings::Mechanism::MicroVm
            )
        );
        let mode = chat.mode;
        let choice = chat.model_config.for_mode(mode).clone();
        let workspace = sessions
            .workspaces
            .get_workspace(chat.workspace_id)
            .await?
            .ok_or_else(|| ServiceError::NotFound(chat.workspace_id.to_string()))?;
        let workspace_root = std::path::PathBuf::from(&workspace.root);
        let workspace_root = workspace_root.canonicalize().unwrap_or(workspace_root);
        // The session's own tree. A worktree is outside the workspace root, so
        // the two are not interchangeable and every per-session reader wants
        // this one.
        let root = crate::agent::worktree::session_root(chat.worktree.as_ref(), &workspace_root);
        let registry = ToolRegistry::new();
        let ctx = Arc::new(crate::agent::tools::ToolContext {
            session_id: session,
            root: root.clone(),
            workspace_root: workspace_root.clone(),
            sessions: Arc::clone(sessions),
            originals: self.originals.clone(),
            settings: self.settings.clone(),
        });
        let models = Arc::new(crate::agent::tools::SessionChildModels {
            session_id: session,
            sessions: Arc::clone(sessions),
            models: Arc::clone(&self.models),
        });
        let search_approval = self
            .approval_required(crate::domain::settings::keys::WEB_SEARCH_APPROVAL)
            .await?;
        let fetch_approval = self
            .approval_required(crate::domain::settings::keys::WEB_FETCH_APPROVAL)
            .await?;
        crate::agent::tools::register_tools_for_mode(
            &registry,
            ctx,
            mode,
            models,
            Arc::clone(&self.search),
            search_approval,
            fetch_approval,
            isolated,
        )
        .map_err(|err| {
            tracing::error!(%session, %err, "failed to register tools");
            ServiceError::Unknown
        })?;
        if mode == AgentMode::Agent {
            if let Some(mcp) = &self.mcp {
                let allows = Arc::new(crate::agent::mcp::SessionAllows {
                    sessions: Arc::clone(sessions),
                    session,
                });
                tracing::info!(%session, "waiting on mcp");
                let opener = mcp.opener();
                mcp.attach(
                    workspace.id,
                    &workspace_root,
                    workspace.mcp_project_sha256.as_deref(),
                    &registry,
                    allows,
                    &opener,
                )
                .await;
                tracing::info!(%session, "mcp ready");
            }
        }
        tracing::info!(%session, mode = mode.as_str(), "prepared the session actor");
        Ok((Arc::new(registry), Some(root), mechanism, mode, choice))
    }

    /// The sandbox this session runs in, for the prompt and the model.
    ///
    /// A stored value wins and nothing else is read. Before it is stored, the
    /// workspace's `intended()`: a sandboxed command cannot run until its card
    /// is answered, and the approving call then runs under that mechanism.
    async fn mechanism_for(
        &self,
        chat: &crate::domain::chat_session::model::ChatSession,
    ) -> Option<crate::domain::settings::Mechanism> {
        use crate::domain::settings::keys;
        if let Some(mechanism) = chat.sandbox.mechanism {
            return Some(mechanism);
        }
        let sessions = self.sessions.as_ref()?;
        let workspace = sessions
            .workspaces
            .get_workspace(chat.workspace_id)
            .await
            .ok()
            .flatten()?;
        let root = std::path::PathBuf::from(&workspace.root);
        let root = root.canonicalize().unwrap_or(root);
        let project_files_on = match self.settings.as_deref() {
            Some(settings) => settings
                .get(keys::SANDBOX_PROJECT_FILES)
                .await
                .ok()
                .flatten()
                .is_some_and(|setting| setting.value == keys::PROJECT_FILES_ON),
            None => false,
        };
        let mechanism = crate::agent::sandbox::project_mechanism::resolve(
            self.settings.as_deref(),
            &root,
            project_files_on,
        )
        .await
        .intended();
        Some(mechanism)
    }

    async fn approval_required(&self, key: &str) -> Result<bool, ServiceError> {
        let Some(settings) = &self.settings else {
            return Ok(true);
        };
        let stored = settings.get(key).await?;
        Ok(crate::domain::settings::keys::approval_required(
            stored.as_ref().map(|setting| setting.value.as_str()),
        ))
    }

    async fn max_iterations(&self) -> Result<u32, ServiceError> {
        let Some(settings) = &self.settings else {
            return Ok(self.config.max_iterations);
        };
        let stored = settings
            .get(crate::domain::settings::keys::MAX_ITERATIONS)
            .await?;
        Ok(crate::domain::settings::keys::parse_iterations(
            stored.as_ref().map(|setting| setting.value.as_str()),
            self.config.max_iterations,
        ))
    }
}

enum Work {
    Instruction {
        instruction: String,
        images: Vec<robi_core::message::ImageAttachment>,
        files: Vec<robi_core::message::FileAttachment>,
    },
    Decision {
        call: ToolCallId,
        reject: Option<String>,
    },
    Compact,
    /// The session's last message is a user message stored at submit, while its
    /// worktree was made. The turn runs from it and appends nothing.
    Stored,
}

#[derive(Default)]
struct Slot {
    cancel: Option<CancellationToken>,
    pending: Option<Work>,
    running: bool,
    /// Bumped each time an actor is started, so stop waits for that actor only.
    generation: u64,
    /// The `Turn` lease this process holds on the session.
    ///
    /// Taken before an actor starts and kept after it goes idle when the turn
    /// paused for approval: releasing there would let another process resume a
    /// call this one is still showing as pending. Dropping it releases one
    /// reference, and the last reference closes the session's `redb` handle.
    lease: Option<LeaseGuard>,
    /// The last `turn_display` ticket issued for this session.
    display_ticket: u64,
    /// Where this session's `turn_display` writes are put in ticket order.
    display: Arc<DisplayOrder>,
    /// The display the last actor of this slot stored when it went idle.
    ///
    /// A new actor starts from it, so an actor that runs no turn, because a
    /// stop dropped its work, puts the row back as it was instead of storing
    /// `idle` over an awaiting call or a failure. `None` until an actor of this
    /// process has gone idle; the row is read instead.
    last_display: Option<TurnDisplay>,
    /// A worktree build for this session is running in the background. A
    /// second send replaces the held instruction and starts no second build.
    preparing: bool,
    /// A delete or a worktree removal is running for this session.
    cleaning: bool,
}

/// Orders one session's `turn_display` writes.
///
/// A display write happens after the slot lock is dropped, so two writes can
/// land in either order: the submit's `Pending` after the actor stored the
/// outcome of the turn it started, or an old actor's `Idle` after the next
/// turn wrote `Pending`. Each write takes a ticket under the slot lock, in the
/// same critical section as the `running` change it describes, and a write
/// whose ticket is older than one already stored is dropped. The lock here
/// covers one session, so it never holds the slot map across a write.
#[derive(Default)]
struct DisplayOrder {
    /// The ticket of the newest write that has been stored.
    stored: Mutex<u64>,
}

/// A place in a session's `turn_display` order, taken under the slot lock.
struct DisplayTicket {
    seq: u64,
    order: Arc<DisplayOrder>,
}

impl Slot {
    fn display_ticket(&mut self) -> DisplayTicket {
        self.display_ticket += 1;
        DisplayTicket {
            seq: self.display_ticket,
            order: Arc::clone(&self.display),
        }
    }
}

/// Store a session's display unless a newer ticket already has.
async fn store_display(
    sessions: Option<&Arc<ChatSessionService>>,
    session: SessionId,
    ticket: DisplayTicket,
    turn_display: TurnDisplay,
) {
    let Some(sessions) = sessions else {
        return;
    };
    let mut stored = ticket.order.stored.lock().await;
    if *stored > ticket.seq {
        tracing::debug!(%session, ?turn_display, "dropped a turn display older than the stored one");
        return;
    }
    if let Err(err) = sessions.set_turn_display(session, turn_display).await {
        tracing::warn!(%session, %err, "failed to store turn display");
    }
    *stored = ticket.seq;
}

struct Slots {
    map: Mutex<HashMap<SessionId, Slot>>,
    /// Signaled when an actor clears `running`.
    idle: Notify,
}

/// Serializes `user_input` for each chat session.
///
/// Cheap to clone: a worktree build runs in a task that owns a clone, so it can
/// start the held instruction when the tree is ready.
#[derive(Clone)]
pub struct SerializedChatRuntime {
    factory: Arc<AgentFactory>,
    slots: Arc<Slots>,
}

impl SerializedChatRuntime {
    pub fn new(factory: AgentFactory) -> Self {
        Self {
            factory: Arc::new(factory),
            slots: Arc::new(Slots {
                map: Mutex::new(HashMap::new()),
                idle: Notify::new(),
            }),
        }
    }

    /// Take the `Turn` lease for a session this process is about to drive.
    ///
    /// No wait: the holder is mid-turn, so a refusal that is already decided
    /// should not be delayed by ten seconds first. Refcounting happens inside the
    /// adapter, so a slot that already holds it is the same owner.
    fn take_turn(&self, slot: &mut Slot, session: SessionId) -> Result<(), ServiceError> {
        if slot.lease.is_some() {
            return Ok(());
        }
        let guard = self
            .factory
            .locks
            .try_acquire(&Resource::Session(session), Scope::Turn)
            .map_err(|error| {
                tracing::info!(%session, refusal = %error, "turn refused: another process owns the chat");
                error.conflict()
            })?;
        slot.lease = Some(guard);
        Ok(())
    }

    /// The display a new actor starts from: the last one this slot stored, or
    /// the row's when no actor of this process has gone idle on the session.
    ///
    /// The row is read before the slot lock, so the caller picks under the lock.
    /// `pending` is never a starting point: it describes a turn, and a row left
    /// on it by an exit is repaired at startup.
    async fn row_display(&self, session: SessionId) -> TurnDisplay {
        let Some(sessions) = &self.factory.sessions else {
            return TurnDisplay::Idle;
        };
        match sessions.get_chat_session(session).await {
            Ok(chat) if chat.turn_display != TurnDisplay::Pending => chat.turn_display,
            Ok(_) => TurnDisplay::Idle,
            Err(err) => {
                tracing::warn!(%session, %err, "failed to read the turn display");
                TurnDisplay::Idle
            }
        }
    }

    fn spawn_actor(
        &self,
        session: SessionId,
        actor: Actor,
        max_iterations: u32,
        initial_display: TurnDisplay,
    ) {
        let model = actor.model;
        let agent = self.factory.build(
            session,
            Arc::clone(&model),
            actor.tools,
            max_iterations,
            actor.mode,
        );
        let slots = Arc::clone(&self.slots);
        let store = Arc::clone(&self.factory.store);
        let sessions = self.factory.sessions.clone();
        let worktrees = self.factory.worktrees.clone();
        tracing::info!(%session, "session actor started");
        tokio::spawn(async move {
            run_actor(
                agent,
                model,
                store,
                sessions,
                worktrees,
                slots,
                session,
                initial_display,
            )
            .await;
        });
    }

    async fn start_actor(
        &self,
        session: SessionId,
        work: Work,
        actor: Actor,
    ) -> Result<(SubmitOutcome, DisplayTicket), ServiceError> {
        // Read before the slot is marked running: an error after that would
        // return with `running` set and no actor to clear it.
        let max_iterations = self.factory.max_iterations().await?;
        let row_display = self.row_display(session).await;
        let mut slots = self.slots.map.lock().await;
        let slot = slots.entry(session).or_default();
        if slot.running {
            match work {
                Work::Instruction {
                    instruction,
                    images,
                    files,
                } => replace_pending(slot, session, instruction, images, files),
                // The stored message is already in the transcript; a running
                // actor answers it on its next turn unless newer work is queued.
                other => {
                    if slot.pending.is_none() {
                        slot.pending = Some(other);
                    }
                }
            }
            return Ok((SubmitOutcome::Accepted, slot.display_ticket()));
        }
        self.take_turn(slot, session)?;
        slot.running = true;
        slot.generation += 1;
        slot.pending = Some(work);
        let ticket = slot.display_ticket();
        let initial_display = slot.last_display.unwrap_or(row_display);
        drop(slots);
        self.spawn_actor(session, actor, max_iterations, initial_display);
        Ok((SubmitOutcome::Accepted, ticket))
    }

    async fn start_decision(
        &self,
        session: SessionId,
        call: ToolCallId,
        reject: Option<String>,
        actor: Actor,
    ) -> Result<DisplayTicket, ServiceError> {
        let max_iterations = self.factory.max_iterations().await?;
        let row_display = self.row_display(session).await;
        let mut slots = self.slots.map.lock().await;
        let slot = slots.entry(session).or_default();
        if slot.running {
            tracing::warn!(%session, "decision refused because the session is running");
            return Err(ServiceError::Conflict("chat session is running".into()));
        }
        self.take_turn(slot, session)?;
        slot.running = true;
        slot.generation += 1;
        slot.pending = Some(Work::Decision { call, reject });
        let ticket = slot.display_ticket();
        let initial_display = slot.last_display.unwrap_or(row_display);
        drop(slots);
        self.spawn_actor(session, actor, max_iterations, initial_display);
        Ok(ticket)
    }

    async fn start_compact(&self, session: SessionId, actor: Actor) -> Result<(), ServiceError> {
        let max_iterations = self.factory.max_iterations().await?;
        let row_display = self.row_display(session).await;
        let mut slots = self.slots.map.lock().await;
        let slot = slots.entry(session).or_default();
        if slot.running {
            tracing::warn!(%session, "compaction refused because the session is running");
            return Err(ServiceError::Conflict("chat session is running".into()));
        }
        self.take_turn(slot, session)?;
        slot.running = true;
        slot.generation += 1;
        slot.pending = Some(Work::Compact);
        let initial_display = slot.last_display.unwrap_or(row_display);
        drop(slots);
        self.spawn_actor(session, actor, max_iterations, initial_display);
        Ok(())
    }

    /// Store an instruction that has to wait for the session's worktree, and
    /// queue its turn without starting an actor.
    ///
    /// The message goes into the transcript now, so it is kept whatever happens
    /// to the setup: a failure, a refusal, or robi stopping. The approval, the
    /// retry, or the finished build starts the turn from it.
    async fn store_held(
        &self,
        session: SessionId,
        instruction: String,
        images: Vec<robi_core::message::ImageAttachment>,
        files: Vec<robi_core::message::FileAttachment>,
    ) -> Result<(), ServiceError> {
        {
            let mut slots = self.slots.map.lock().await;
            let slot = slots.entry(session).or_default();
            if slot.running {
                replace_pending(slot, session, instruction, images, files);
                return Ok(());
            }
        }
        let mode = match &self.factory.sessions {
            Some(sessions) => sessions.get_chat_session(session).await?.mode,
            None => AgentMode::Agent,
        };
        let skills = skill_loads(self.factory.sessions.as_ref(), session, &instruction).await;
        let message = robi_core::message::Message::user_with_images(instruction, images)
            .with_skills(skills)
            .with_files(files)
            .with_mode_label(mode.as_str());
        let id = message.id;
        self.factory
            .store
            .append(session, message)
            .await
            .map_err(|err| {
                tracing::error!(%session, %err, "held instruction could not be stored");
                ServiceError::Unknown
            })?;
        self.factory
            .events
            .emit(robi_core::event::Event::MessageAdded {
                session,
                message: id,
            })
            .await;
        tracing::info!(%session, "instruction stored until the worktree setup is decided");
        let mut slots = self.slots.map.lock().await;
        let slot = slots.entry(session).or_default();
        if slot.pending.is_none() {
            slot.pending = Some(Work::Stored);
        }
        Ok(())
    }

    /// Run the session's worktree build in the background, once.
    ///
    /// A build already running for the session is left alone: the instruction a
    /// second send held replaced the first, and the running build starts it.
    ///
    /// The build holds the session's `Turn` lease for its whole run, so another
    /// process neither starts a second build nor, at its startup, mistakes this
    /// one for a build that was interrupted.
    async fn spawn_build(&self, session: SessionId) -> Result<(), ServiceError> {
        if let Some(lease) = self.reserve_build(session).await? {
            self.run_build(session, lease);
        }
        Ok(())
    }

    /// Take the session's `Turn` lease for a build and mark it preparing.
    /// `None` when a build is already running here, or there is no harness.
    async fn reserve_build(&self, session: SessionId) -> Result<Option<LeaseGuard>, ServiceError> {
        if self.factory.worktrees.is_none() {
            return Ok(None);
        }
        let mut slots = self.slots.map.lock().await;
        let slot = slots.entry(session).or_default();
        if slot.preparing {
            return Ok(None);
        }
        let lease = self
            .factory
            .locks
            .try_acquire(&Resource::Session(session), Scope::Turn)
            .map_err(|error| {
                tracing::info!(%session, refusal = %error, "worktree build refused: another process owns the chat");
                error.conflict()
            })?;
        slot.preparing = true;
        Ok(Some(lease))
    }

    async fn release_build(&self, session: SessionId) {
        let mut slots = self.slots.map.lock().await;
        slots.entry(session).or_default().preparing = false;
    }

    fn run_build(&self, session: SessionId, lease: LeaseGuard) {
        let Some(worktrees) = self.factory.worktrees.clone() else {
            return;
        };
        let runtime = self.clone();
        tokio::spawn(async move {
            let outcome = worktrees.build(session).await;
            {
                let mut slots = runtime.slots.map.lock().await;
                slots.entry(session).or_default().preparing = false;
            }
            match outcome {
                Ok(crate::agent::worktree::Preparation::Ready) => {
                    // A session named while its tree was still building keeps the
                    // id-only branch, because `rename_branch` refuses a tree that
                    // is not ready yet. The tree is ready now, so rename here.
                    runtime.rename_branch_if_titled(session).await;
                    if let Some(note) = worktrees.hand_over_note(session).await {
                        runtime.note_held_message(session, &note).await;
                    }
                    if let Err(err) = runtime.resume_pending(session).await {
                        tracing::warn!(%session, %err, "held instruction did not start after worktree setup");
                        if let Some(sessions) = &runtime.factory.sessions {
                            sessions.publish_user_error(format!(
                                "The worktree is ready, but your message did not start: {}",
                                err.user_message()
                            ));
                        }
                    }
                }
                Ok(crate::agent::worktree::Preparation::Waiting) => {}
                Err(err) => {
                    tracing::warn!(%session, %err, "worktree build could not store its outcome")
                }
            }
            // Held until the instruction has started, so the actor's own lease
            // takes over from this one without a gap.
            drop(lease);
        });
    }

    /// Put a line from the harness in front of the held user message, so the
    /// model and the transcript both read what happened to the tree before the
    /// turn. Only an unanswered last user message is changed.
    async fn note_held_message(&self, session: SessionId, note: &str) {
        let Ok(messages) = self.factory.store.messages(session).await else {
            return;
        };
        let Some(mut message) = messages.last().cloned() else {
            return;
        };
        if message.role != robi_core::message::Role::User {
            return;
        }
        message.content = format!("[robi] {note}\n\n{}", message.content);
        let id = message.id;
        if let Err(err) = self.factory.store.update(session, message).await {
            tracing::warn!(%session, %err, "worktree note was not added to the held message");
            return;
        }
        self.factory
            .events
            .emit(robi_core::event::Event::MessageUpdated {
                session,
                message: id,
            })
            .await;
    }

    /// Start the turn for a user message stored while the worktree was made.
    async fn start_stored(&self, session: SessionId) -> Result<(), ServiceError> {
        let (tools, workspace, mechanism, mode, choice) =
            self.factory.session_registry(session).await?;
        let model = self
            .factory
            .session_model(
                session,
                Arc::clone(&tools),
                workspace,
                mechanism,
                mode,
                choice,
            )
            .await
            .inspect_err(|error| {
                tracing::error!(%session, %error, "failed to build the session model");
            })?;
        let (_, ticket) = self
            .start_actor(session, Work::Stored, Actor { model, tools, mode })
            .await?;
        self.note_turn_display(session, ticket).await;
        Ok(())
    }

    async fn last_is_unanswered(&self, session: SessionId) -> bool {
        self.factory
            .store
            .messages(session)
            .await
            .ok()
            .and_then(|messages| messages.last().map(|message| message.role))
            == Some(robi_core::message::Role::User)
    }

    /// Give the branch the session's title, once the tree it names exists.
    ///
    /// [`ChatSessionService::set_title_if_unset`] already asks for this, but a
    /// title that lands while the worktree is `preparing` gets nothing from it,
    /// and the post-turn task skips a session that has a title. The tree-ready
    /// moment is the first one that can rename.
    async fn rename_branch_if_titled(&self, session: SessionId) {
        let (Some(worktrees), Some(sessions)) = (&self.factory.worktrees, &self.factory.sessions)
        else {
            return;
        };
        let Ok(chat) = sessions.get_chat_session(session).await else {
            return;
        };
        if let Some(title) = chat.title.as_deref() {
            worktrees.rename_branch(session, title).await;
        }
    }

    async fn note_turn_display(&self, session: SessionId, ticket: DisplayTicket) {
        store_display(
            self.factory.sessions.as_ref(),
            session,
            ticket,
            TurnDisplay::Pending,
        )
        .await;
    }

    /// Build the model the session's actor will hold, without tools.
    ///
    /// Used to read the context window for a manual compact, which runs no
    /// tools.
    async fn window_for(&self, session: SessionId) -> Result<Option<u64>, ServiceError> {
        let Some(sessions) = &self.factory.sessions else {
            return Ok(None);
        };
        let chat = sessions.get_chat_session(session).await?;
        let choice = chat.model_config.for_mode(chat.mode).clone();
        let model = self
            .factory
            .models
            .model(
                Arc::new(ToolRegistry::new()),
                None,
                self.factory.mechanism_for(&chat).await,
                chat.mode,
                choice,
            )
            .await?;
        Ok(model.context_window())
    }

    /// Build the session's compactor, if the factory has one.
    fn compactor_handle(
        &self,
        session: SessionId,
    ) -> Option<Arc<crate::agent::compact::SessionCompactor>> {
        self.factory.compactor(session)
    }

    async fn actor_running(&self, session: SessionId) -> bool {
        self.slots
            .map
            .lock()
            .await
            .get(&session)
            .is_some_and(|slot| slot.running)
    }
}

#[async_trait]
impl ChatRuntime for SerializedChatRuntime {
    async fn submit(
        &self,
        session: SessionId,
        instruction: String,
        images: Vec<robi_core::message::ImageAttachment>,
        files: Vec<robi_core::message::FileAttachment>,
    ) -> Result<SubmitOutcome, ServiceError> {
        if let Some(ticket) = interrupt_if_running(
            &self.slots,
            session,
            &instruction,
            images.clone(),
            files.clone(),
        )
        .await
        {
            self.note_turn_display(session, ticket).await;
            return Ok(SubmitOutcome::Accepted);
        }

        // The worktree gate, before the registry is built: the registry's root is
        // the tree the turn will run in, and that is the tree the gate makes.
        // A session waiting on its setup keeps the instruction in the slot, so
        // the approval or the retry resumes the exact text the user sent.
        //
        // `begin` is fast: it refuses a bad table or a full workspace here, so the
        // composer keeps the draft. Making the tree and running its setup happen
        // in the background, and the row says how far they got.
        if let Some(worktrees) = &self.factory.worktrees {
            match worktrees.begin(session).await? {
                crate::agent::worktree::Gate::Ready => {}
                crate::agent::worktree::Gate::Waiting => {
                    self.store_held(session, instruction, images, files).await?;
                    return Ok(SubmitOutcome::Held);
                }
                crate::agent::worktree::Gate::Build => {
                    // The lease first: a chat another process drives is refused
                    // before anything is stored, so the composer keeps the draft.
                    let lease = self.reserve_build(session).await?;
                    if let Err(err) = self.store_held(session, instruction, images, files).await {
                        if lease.is_some() {
                            self.release_build(session).await;
                        }
                        return Err(err);
                    }
                    if let Some(lease) = lease {
                        self.run_build(session, lease);
                    }
                    return Ok(SubmitOutcome::Held);
                }
            }
        }

        // Resolve before the slot is marked running, so a missing key does not
        // leave an actor that will never start. A paused turn is settled inside
        // `user_input`, which rejects the calls still waiting.
        let (tools, workspace, mechanism, mode, choice) =
            self.factory.session_registry(session).await?;

        if self.actor_running(session).await {
            let mut slots = self.slots.map.lock().await;
            let slot = slots.entry(session).or_default();
            if slot.running {
                replace_pending(slot, session, instruction, images, files);
                let ticket = slot.display_ticket();
                drop(slots);
                self.note_turn_display(session, ticket).await;
                return Ok(SubmitOutcome::Accepted);
            }
        }
        let model = match self
            .factory
            .session_model(
                session,
                Arc::clone(&tools),
                workspace,
                mechanism,
                mode,
                choice,
            )
            .await
        {
            Ok(model) => model,
            Err(error) => {
                tracing::error!(%session, %error, "failed to build the session model");
                return Err(error);
            }
        };
        let (outcome, ticket) = self
            .start_actor(
                session,
                Work::Instruction {
                    instruction,
                    images,
                    files,
                },
                Actor { model, tools, mode },
            )
            .await?;
        self.note_turn_display(session, ticket).await;
        Ok(outcome)
    }

    async fn decide(
        &self,
        session: SessionId,
        call: ToolCallId,
        reject: Option<String>,
    ) -> Result<(), ServiceError> {
        if self.actor_running(session).await {
            tracing::warn!(%session, "decision refused because the session is running");
            return Err(ServiceError::Conflict("chat session is running".into()));
        }
        let (tools, workspace, mechanism, mode, choice) =
            self.factory.session_registry(session).await?;
        let model = match self
            .factory
            .session_model(
                session,
                Arc::clone(&tools),
                workspace,
                mechanism,
                mode,
                choice,
            )
            .await
        {
            Ok(model) => model,
            Err(error) => {
                tracing::error!(%session, %error, "failed to build the session model");
                return Err(error);
            }
        };
        let approved = reject.is_none();
        tracing::info!(%session, %call, approved, "tool decision accepted");
        let ticket = self
            .start_decision(session, call, reject, Actor { model, tools, mode })
            .await?;
        self.note_turn_display(session, ticket).await;
        Ok(())
    }

    async fn resume_pending(&self, session: SessionId) -> Result<(), ServiceError> {
        if self.actor_running(session).await {
            // A running actor will pick the work up itself.
            return Ok(());
        }
        let held = {
            let mut slots = self.slots.map.lock().await;
            let slot = slots.entry(session).or_default();
            slot.pending.take()
        };
        match held {
            Some(Work::Instruction {
                instruction,
                images,
                files,
            }) => self
                .submit(session, instruction, images, files)
                .await
                .map(|_| ()),
            Some(Work::Stored) => self.start_stored(session).await,
            // Nothing queued in this process, as after a restart: a user
            // message stored at submit and never answered still gets its turn.
            None if self.last_is_unanswered(session).await => self.start_stored(session).await,
            Some(other) => {
                let mut slots = self.slots.map.lock().await;
                let slot = slots.entry(session).or_default();
                if slot.pending.is_none() {
                    slot.pending = Some(other);
                }
                Ok(())
            }
            None => Ok(()),
        }
    }

    async fn decide_worktree(&self, session: SessionId, action: &str) -> Result<(), ServiceError> {
        let worktrees = self
            .factory
            .worktrees
            .as_ref()
            .ok_or_else(|| ServiceError::NotFound(format!("{session} has no worktree")))?;
        let action = crate::agent::worktree::WorktreeAction::parse(action)
            .map_err(ServiceError::BadRequest)?;
        match worktrees.decide(session, action).await? {
            crate::agent::worktree::Gate::Ready => self.resume_pending(session).await,
            crate::agent::worktree::Gate::Waiting => Ok(()),
            crate::agent::worktree::Gate::Build => self.spawn_build(session).await,
        }
    }

    async fn is_busy(&self, session: SessionId) -> bool {
        self.slots
            .map
            .lock()
            .await
            .get(&session)
            .is_some_and(|slot| slot.running || slot.preparing || slot.cleaning)
    }

    async fn set_cleaning(&self, session: SessionId, cleaning: bool) {
        self.slots
            .map
            .lock()
            .await
            .entry(session)
            .or_default()
            .cleaning = cleaning;
    }

    async fn wait_for_build(&self, session: SessionId) {
        loop {
            let preparing = self
                .slots
                .map
                .lock()
                .await
                .get(&session)
                .is_some_and(|slot| slot.preparing);
            if !preparing {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }

    async fn busy_session_ids(&self) -> Vec<SessionId> {
        let slots = self.slots.map.lock().await;
        slots
            .iter()
            .filter(|(_, slot)| slot.running || slot.preparing || slot.cleaning)
            .map(|(id, _)| *id)
            .collect()
    }

    async fn running_session_ids(&self) -> Vec<SessionId> {
        let slots = self.slots.map.lock().await;
        let mut ids: Vec<SessionId> = slots
            .iter()
            .filter(|(_, slot)| slot.running)
            .map(|(id, _)| *id)
            .collect();
        ids.sort();
        ids
    }

    async fn stop(&self, session: SessionId) -> Result<(), ServiceError> {
        let generation = {
            let mut slots = self.slots.map.lock().await;
            let Some(slot) = slots.get_mut(&session) else {
                return Ok(());
            };
            if !slot.running {
                return Ok(());
            }
            tracing::info!(%session, "stopping the session actor");
            if let Some(cancel) = &slot.cancel {
                cancel.cancel();
            }
            slot.pending = None;
            slot.generation
        };

        loop {
            let notified = self.slots.idle.notified();
            tokio::pin!(notified);
            let still_this_actor = self
                .slots
                .map
                .lock()
                .await
                .get(&session)
                .is_some_and(|slot| slot.running && slot.generation == generation);
            if !still_this_actor {
                tracing::info!(%session, "session actor stopped");
                return Ok(());
            }
            notified.await;
        }
    }

    async fn compact(&self, session: SessionId) -> Result<(), ServiceError> {
        if self.actor_running(session).await {
            tracing::warn!(%session, "compaction refused because the session is running");
            return Err(ServiceError::Conflict("chat session is running".into()));
        }
        // Feasibility is checked before the slot is reserved, so a refusal is a
        // 4xx on the request rather than a failure inside the actor.
        let compactor = self
            .compactor_handle(session)
            .ok_or_else(|| ServiceError::Conflict("compaction is not configured".into()))?;
        let window = self.window_for(session).await?;
        if let Err(refusal) = compactor.feasibility(window).await {
            return match refusal.conflict_message() {
                Some(message) => Err(ServiceError::Conflict(message.to_owned())),
                None => Err(ServiceError::Unknown),
            };
        }

        // The actor's model only needs to expose the window; the compactor
        // builds its own no-tools model. A tools-less build is enough.
        let (tools, workspace, mechanism, mode, choice) =
            self.factory.session_registry(session).await?;
        let model = self
            .factory
            .session_model(
                session,
                Arc::clone(&tools),
                workspace,
                mechanism,
                mode,
                choice,
            )
            .await?;
        self.start_compact(session, Actor { model, tools, mode })
            .await
    }
}

/// Release the `Turn` lease unless the transcript still has an unfinished call.
///
/// A paused turn keeps it. The actor goes idle when a turn pauses for approval,
/// so releasing here would let a second process resume a call this one is still
/// showing as pending. `unresolved_turn` is the same test the loop uses to decide
/// whether a transcript is mid-turn, so the two cannot drift.
///
/// `generation` is the actor that read the transcript. A newer actor can start,
/// pause, and go idle between that read and the lock below, so the read says
/// nothing about the transcript once the generation has moved on; that actor
/// settles the lease itself.
async fn settle_lease(
    store: &Arc<dyn MessageStore>,
    slots: &Arc<Slots>,
    session: SessionId,
    generation: u64,
) {
    let paused = match store.messages(session).await {
        Ok(messages) => robi_core::message::unresolved_turn(&messages).is_some(),
        Err(err) => {
            // Cannot tell, so do not hoard the session: the next start reconciles
            // the display, and a wrong release is recoverable where a held lock
            // the user cannot see is not.
            tracing::warn!(%session, %err, "could not read the transcript to settle the lease");
            false
        }
    };
    if paused {
        tracing::info!(%session, "keeping the session lease: the turn is paused");
        return;
    }
    let mut guard = slots.map.lock().await;
    if let Some(slot) = guard.get_mut(&session) {
        if slot.running || slot.generation != generation {
            // A new actor took the session between the read and this lock.
            return;
        }
        if slot.lease.take().is_some() {
            tracing::info!(%session, "released the session lease");
        }
    }
}

async fn interrupt_if_running(
    slots: &Slots,
    session: SessionId,
    instruction: &str,
    images: Vec<robi_core::message::ImageAttachment>,
    files: Vec<robi_core::message::FileAttachment>,
) -> Option<DisplayTicket> {
    let mut slots = slots.map.lock().await;
    let slot = slots.get_mut(&session)?;
    if !slot.running {
        return None;
    }
    replace_pending(slot, session, instruction.to_owned(), images, files);
    Some(slot.display_ticket())
}

fn replace_pending(
    slot: &mut Slot,
    session: SessionId,
    instruction: String,
    images: Vec<robi_core::message::ImageAttachment>,
    files: Vec<robi_core::message::FileAttachment>,
) {
    tracing::info!(%session, "replaced the pending instruction");
    if let Some(cancel) = &slot.cancel {
        cancel.cancel();
    }
    slot.pending = Some(Work::Instruction {
        instruction,
        images,
        files,
    });
}

async fn decide_then_resume(
    agent: &Agent,
    session: SessionId,
    call: ToolCallId,
    reject: Option<String>,
    cancel: CancellationToken,
) -> TurnOutcome {
    let settled = match &reject {
        Some(reason) => agent.reject(session, call, reason).await,
        None => agent.approve(session, call).await,
    };
    if let Err(error) = settled {
        tracing::error!(%session, %call, %error, "failed to settle a tool call");
        return TurnOutcome::Failed(error);
    }
    agent.resume(session, cancel).await
}

async fn skill_loads(
    sessions: Option<&Arc<ChatSessionService>>,
    session: SessionId,
    instruction: &str,
) -> Vec<robi_core::message::SkillLoad> {
    let Some(sessions) = sessions else {
        return Vec::new();
    };
    let Ok(chat) = sessions.get_chat_session(session).await else {
        return Vec::new();
    };
    let Ok(Some(workspace)) = sessions.workspaces.get_workspace(chat.workspace_id).await else {
        return Vec::new();
    };
    let root = std::path::PathBuf::from(&workspace.root);
    let home = crate::adapters::settings::home_dir()
        .ok()
        .and_then(|dir| dir.parent().map(|parent| parent.to_path_buf()));
    let skills = crate::agent::blocking::call(move || {
        let root = root.canonicalize().unwrap_or(root);
        crate::agent::skills::scan(home.as_deref(), Some(&root))
    })
    .await
    .unwrap_or_default();
    crate::agent::skills::loads_for_text(instruction, &skills)
}

// Eight parameters, one per thing the loop needs after the actor is built. The
// list grew by one with the worktree harness, which owns the branch rename that
// follows a title; bundling that with `sessions` would hide how little else
// shares the handle.
#[allow(clippy::too_many_arguments)]
async fn run_actor(
    agent: Agent,
    model: Arc<dyn Model>,
    store: Arc<dyn MessageStore>,
    sessions: Option<Arc<ChatSessionService>>,
    worktrees: Option<Arc<crate::agent::worktree::Worktrees>>,
    slots: Arc<Slots>,
    session: SessionId,
    initial_display: TurnDisplay,
) {
    // Stored as is when the actor runs no turn: a stop dropped its work.
    let mut display = initial_display;
    loop {
        let (work, cancel) = {
            let mut guard = slots.map.lock().await;
            let Some(slot) = guard.get_mut(&session) else {
                tracing::error!(%session, "session actor lost its slot");
                drop(guard);
                slots.idle.notify_waiters();
                return;
            };
            let Some(work) = slot.pending.take() else {
                slot.running = false;
                slot.cancel = None;
                let generation = slot.generation;
                let ticket = slot.display_ticket();
                slot.last_display = Some(display);
                tracing::info!(%session, "session actor idle");
                drop(guard);
                slots.idle.notify_waiters();
                store_display(sessions.as_ref(), session, ticket, display).await;
                // Last, because it decides whether this process still owns the
                // session, and the answer depends on the transcript the turn
                // just wrote.
                settle_lease(&store, &slots, session, generation).await;
                return;
            };
            let cancel = CancellationToken::new();
            slot.cancel = Some(cancel.clone());
            (work, cancel)
        };

        let titled = matches!(
            work,
            Work::Instruction { .. } | Work::Decision { .. } | Work::Stored
        );
        let outcome = match work {
            Work::Instruction {
                instruction,
                images,
                files,
            } => {
                tracing::info!(%session, "session actor started a turn");
                let skills = skill_loads(sessions.as_ref(), session, &instruction).await;
                agent
                    .user_input_with_skills(session, &instruction, skills, images, files, cancel)
                    .await
            }
            Work::Stored => {
                tracing::info!(%session, "session actor started a turn from a stored message");
                agent.run_stored_input(session, cancel).await
            }
            Work::Decision { call, reject } => {
                tracing::info!(
                    %session,
                    %call,
                    approved = reject.is_none(),
                    "session actor resumed a turn"
                );
                decide_then_resume(&agent, session, call, reject, cancel).await
            }
            Work::Compact => {
                tracing::info!(%session, "session actor started a compact");
                match agent
                    .compact(session, robi_core::compact::CompactTrigger::Manual, cancel)
                    .await
                {
                    Ok(outcome) => {
                        tracing::info!(%session, ?outcome, "compaction finished");
                        TurnOutcome::Complete
                    }
                    Err(error) => {
                        tracing::error!(%session, %error, "compaction failed");
                        TurnOutcome::Failed(robi_core::error::AgentError::Compaction(
                            error.to_string(),
                        ))
                    }
                }
            }
        };
        match &outcome {
            TurnOutcome::Complete => {
                tracing::info!(%session, "chat turn completed");
            }
            TurnOutcome::Paused => {
                tracing::info!(%session, "chat turn paused for approval");
            }
            TurnOutcome::Cancelled => {
                tracing::info!(%session, "chat turn cancelled");
            }
            TurnOutcome::Failed(error) => {
                tracing::error!(%session, %error, "chat turn failed");
            }
        }
        display = crate::domain::chat_session::model::TurnDisplay::from_outcome(&outcome);
        let title_sessions = if titled && matches!(outcome, TurnOutcome::Complete) {
            sessions.clone()
        } else {
            None
        };
        if let Some(sessions) = title_sessions {
            let model = Arc::clone(&model);
            let store = Arc::clone(&store);
            let worktrees = worktrees.clone();
            tokio::spawn(async move {
                title_completed_turn(session, model, store, sessions, worktrees).await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::domain::chat_session::lease::{
        LeaseError, LeaseGuard, LeaseHolder, Locks, MemoryLocks, Resource, Scope,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use robi_core::config::LoopConfig;
    use robi_core::error::{ModelError, StoreError, ToolError};
    use robi_core::event::NopSink;
    use robi_core::ids::{MessageId, SessionId, WorkspaceId};
    use robi_core::message::{Message, Role, ToolCall};
    use robi_core::model::{Delta, Model, ModelStream};
    use robi_core::store::MessageStore;
    use robi_core::tool::{ApprovalDecision, Tool, ToolRegistry, ToolRun};
    use tokio::sync::{mpsc, Notify};
    use tokio_util::sync::CancellationToken;

    use super::{AgentFactory, SerializedChatRuntime};
    use crate::adapters::model_source::{FixedModelSource, ModelSource};
    use crate::domain::chat_message::runtime::{ChatRuntime, SubmitOutcome};
    use crate::domain::chat_session::{
        model::{
            AgentMode, ChatSession, CreateChatSessionCommand, ModeOverride, ModelConfig,
            TurnDisplay,
        },
        repo::ChatSessionRepository,
        service::ChatSessionService,
    };
    use crate::domain::error::ServiceError;
    use crate::domain::events::{EventBus, SESSION_UPDATED};
    use crate::domain::workspace::repo::AnyWorkspace;

    struct MemoryStore {
        sessions: Mutex<Vec<SessionId>>,
        messages: Mutex<std::collections::HashMap<SessionId, Vec<Message>>>,
    }

    impl MemoryStore {
        fn new() -> Self {
            Self {
                sessions: Mutex::new(Vec::new()),
                messages: Mutex::new(std::collections::HashMap::new()),
            }
        }

        /// Hold a transcript for a session whose row another repository made.
        fn adopt(&self, id: SessionId) {
            self.sessions.lock().expect("sessions").push(id);
            self.messages
                .lock()
                .expect("messages")
                .insert(id, Vec::new());
        }
    }

    #[async_trait]
    impl MessageStore for MemoryStore {
        fn create_session(&self, _workspace: WorkspaceId) -> SessionId {
            let id = SessionId::new();
            self.sessions.lock().expect("sessions").push(id);
            self.messages
                .lock()
                .expect("messages")
                .insert(id, Vec::new());
            id
        }

        fn has_session(&self, session: SessionId) -> bool {
            self.sessions.lock().expect("sessions").contains(&session)
        }

        async fn messages(&self, session: SessionId) -> Result<Vec<Message>, StoreError> {
            self.messages
                .lock()
                .expect("messages")
                .get(&session)
                .cloned()
                .ok_or(StoreError::SessionNotFound(session))
        }

        async fn message(
            &self,
            session: SessionId,
            id: MessageId,
        ) -> Result<Option<Message>, StoreError> {
            let messages = self.messages.lock().expect("messages");
            let transcript = messages
                .get(&session)
                .ok_or(StoreError::SessionNotFound(session))?;
            Ok(transcript.iter().find(|message| message.id == id).cloned())
        }

        async fn append(&self, session: SessionId, message: Message) -> Result<(), StoreError> {
            let mut messages = self.messages.lock().expect("messages");
            let transcript = messages
                .get_mut(&session)
                .ok_or(StoreError::SessionNotFound(session))?;
            transcript.push(message);
            Ok(())
        }

        async fn update(&self, session: SessionId, message: Message) -> Result<(), StoreError> {
            let mut messages = self.messages.lock().expect("messages");
            let transcript = messages
                .get_mut(&session)
                .ok_or(StoreError::SessionNotFound(session))?;
            if let Some(existing) = transcript.iter_mut().find(|stored| stored.id == message.id) {
                *existing = message;
            } else {
                transcript.push(message);
            }
            Ok(())
        }

        async fn replace_prefix(
            &self,
            session: SessionId,
            delete: &[MessageId],
            summary: Message,
        ) -> Result<(), StoreError> {
            let mut messages = self.messages.lock().expect("messages");
            let transcript = messages
                .get_mut(&session)
                .ok_or(StoreError::SessionNotFound(session))?;
            transcript.retain(|message| !delete.contains(&message.id));
            transcript.insert(0, summary);
            Ok(())
        }
    }

    struct GateModel {
        started: mpsc::UnboundedSender<usize>,
        release: Arc<Notify>,
        transcripts: Arc<Mutex<Vec<Vec<String>>>>,
        calls: AtomicUsize,
        in_flight: AtomicUsize,
        max_in_flight: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl Model for GateModel {
        async fn generate(
            &self,
            _session: SessionId,
            transcript: &[Message],
            cancel: CancellationToken,
        ) -> Result<ModelStream, ModelError> {
            let users = transcript
                .iter()
                .filter(|message| message.role == Role::User)
                .map(|message| message.content.clone())
                .collect();
            self.transcripts.lock().expect("transcripts").push(users);

            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(now, Ordering::SeqCst);
            let _guard = InFlight(&self.in_flight);
            let _ = self.started.send(call);

            if call == 1 {
                cancel.cancelled().await;
                let (_tx, rx) = mpsc::channel(1);
                return Ok(ModelStream::new(rx));
            }

            self.release.notified().await;
            let (tx, rx) = mpsc::channel(1);
            let _ = tx
                .send(Delta::Finished(Box::new(Message::assistant("done"))))
                .await;
            Ok(ModelStream::new(rx))
        }
    }

    struct InFlight<'a>(&'a AtomicUsize);

    impl Drop for InFlight<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn runtime(store: Arc<dyn MessageStore>, model: Arc<dyn Model>) -> SerializedChatRuntime {
        runtime_with(store, model, Arc::new(ToolRegistry::new()))
    }

    fn runtime_with(
        store: Arc<dyn MessageStore>,
        model: Arc<dyn Model>,
        tools: Arc<ToolRegistry>,
    ) -> SerializedChatRuntime {
        runtime_under(store, model, tools, Arc::new(MemoryLocks::new()))
    }

    fn runtime_under(
        store: Arc<dyn MessageStore>,
        model: Arc<dyn Model>,
        tools: Arc<ToolRegistry>,
        locks: Arc<dyn Locks>,
    ) -> SerializedChatRuntime {
        SerializedChatRuntime::new(AgentFactory {
            locks,
            store,
            events: Arc::new(NopSink),
            models: Arc::new(FixedModelSource::new(model)),
            tools,
            config: LoopConfig::default(),
            sessions: None,
            bus: None,
            search: idle_search(),
            settings: None,
            mcp: None,
            originals: None,
            worktrees: None,
        })
    }

    #[tokio::test]
    async fn a_newer_instruction_cancels_the_in_flight_turn() {
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let release = Arc::new(Notify::new());
        let transcripts = Arc::new(Mutex::new(Vec::new()));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let runtime = runtime(
            store.clone(),
            Arc::new(GateModel {
                started: started_tx,
                release: Arc::clone(&release),
                transcripts: Arc::clone(&transcripts),
                calls: AtomicUsize::new(0),
                in_flight: AtomicUsize::new(0),
                max_in_flight: Arc::clone(&max_in_flight),
            }),
        );

        assert_eq!(
            runtime
                .submit(session, "first".into(), Vec::new(), Vec::new())
                .await
                .unwrap(),
            SubmitOutcome::Accepted
        );
        let first = tokio::time::timeout(Duration::from_secs(5), started_rx.recv())
            .await
            .expect("first model call")
            .expect("started channel");
        assert_eq!(first, 1);

        assert_eq!(
            runtime
                .submit(session, "second".into(), Vec::new(), Vec::new())
                .await
                .unwrap(),
            SubmitOutcome::Accepted
        );
        let second = tokio::time::timeout(Duration::from_secs(5), started_rx.recv())
            .await
            .expect("second model call")
            .expect("started channel");
        assert_eq!(second, 2);
        assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);
        assert_eq!(
            transcripts.lock().expect("transcripts").as_slice(),
            &[
                vec!["first".to_owned()],
                vec!["first".to_owned(), "second".to_owned()]
            ]
        );

        release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let messages = store.messages(session).await.unwrap();
                if messages.iter().any(|message| message.content == "done") {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("second turn finishes");
    }

    #[tokio::test]
    async fn stop_cancels_the_in_flight_turn_and_waits_until_the_actor_exits() {
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let transcripts = Arc::new(Mutex::new(Vec::new()));
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let runtime = runtime(
            store.clone(),
            Arc::new(GateModel {
                started: started_tx,
                release: Arc::new(Notify::new()),
                transcripts,
                calls: AtomicUsize::new(0),
                in_flight: AtomicUsize::new(0),
                max_in_flight: Arc::new(AtomicUsize::new(0)),
            }),
        );

        runtime
            .submit(session, "first".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        let started = tokio::time::timeout(Duration::from_secs(5), started_rx.recv())
            .await
            .expect("model call")
            .expect("started channel");
        assert_eq!(started, 1);

        tokio::time::timeout(Duration::from_secs(5), runtime.stop(session))
            .await
            .expect("stop returns")
            .unwrap();
        assert!(runtime.running_session_ids().await.is_empty());

        let messages = store.messages(session).await.unwrap();
        assert_eq!(
            messages
                .iter()
                .map(|message| message.content.as_str())
                .collect::<Vec<_>>(),
            vec!["first"]
        );

        runtime.stop(session).await.unwrap();
        assert!(runtime.running_session_ids().await.is_empty());
    }

    #[tokio::test]
    async fn a_pending_approval_is_rejected_and_the_instruction_is_appended() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        store
            .append(
                session,
                Message::assistant_with_tool_calls(
                    "run",
                    vec![ToolCall::new("shell", serde_json::json!({}))],
                ),
            )
            .await
            .unwrap();
        let before = store.messages(session).await.unwrap();
        let tools = ToolRegistry::new();
        tools
            .register(Arc::new(GateTool {
                name: "shell",
                decision: ApprovalDecision::NeedsApproval,
            }))
            .unwrap();
        let runtime = runtime_with(
            store.clone(),
            Arc::new(robi_core::model::UnavailableModel),
            Arc::new(tools),
        );

        assert_eq!(
            runtime
                .submit(session, "hello".into(), Vec::new(), Vec::new())
                .await
                .unwrap(),
            SubmitOutcome::Accepted
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let messages = store.messages(session).await.unwrap();
                if messages.iter().any(|message| message.content == "hello") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the instruction was appended");
        let messages = store.messages(session).await.unwrap();
        assert!(messages.len() > before.len());
        let call = &messages[0].tool_calls[0];
        assert_eq!(
            call.approval_status,
            robi_core::message::ApprovalStatus::Rejected
        );
        assert!(call.execution_status.is_terminal());
        let hello = messages
            .iter()
            .position(|message| message.content == "hello")
            .unwrap();
        assert!(
            messages[..hello]
                .iter()
                .any(|message| message.role == robi_core::message::Role::Tool),
            "the rejection is stored before the new message"
        );
    }

    #[tokio::test]
    async fn an_unfinished_call_that_needs_no_approval_is_settled() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        store
            .append(
                session,
                Message::assistant_with_tool_calls(
                    "check",
                    vec![ToolCall::new("diagnostics", serde_json::json!({}))],
                ),
            )
            .await
            .unwrap();
        let tools = ToolRegistry::new();
        tools
            .register(Arc::new(GateTool {
                name: "diagnostics",
                decision: ApprovalDecision::AllowImmediately,
            }))
            .unwrap();
        let runtime = runtime_with(
            store.clone(),
            Arc::new(robi_core::model::UnavailableModel),
            Arc::new(tools),
        );

        assert_eq!(
            runtime
                .submit(session, "hello".into(), Vec::new(), Vec::new())
                .await
                .unwrap(),
            SubmitOutcome::Accepted
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let messages = store.messages(session).await.unwrap();
                if messages.iter().any(|message| message.content == "hello") {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the instruction was appended");
        let messages = store.messages(session).await.unwrap();
        let call = &messages[0].tool_calls[0];
        assert_eq!(
            call.execution_status,
            robi_core::message::ExecutionStatus::Succeeded
        );
    }

    struct GateTool {
        name: &'static str,
        decision: ApprovalDecision,
    }

    #[async_trait]
    impl Tool for GateTool {
        fn name(&self) -> &str {
            self.name
        }

        fn description(&self) -> &str {
            "a test tool"
        }

        fn parameters(&self) -> serde_json::Value {
            serde_json::json!({})
        }

        async fn requires_approval(&self, _args: &serde_json::Value) -> ApprovalDecision {
            self.decision
        }

        async fn execute(
            &self,
            _args: serde_json::Value,
            _run: ToolRun,
        ) -> Result<serde_json::Value, ToolError> {
            Ok(serde_json::json!({"ok": true}))
        }
    }

    struct HoldModel {
        started: mpsc::UnboundedSender<SessionId>,
        release: CancellationToken,
    }

    #[async_trait]
    impl Model for HoldModel {
        async fn generate(
            &self,
            session: SessionId,
            _transcript: &[Message],
            _cancel: CancellationToken,
        ) -> Result<ModelStream, ModelError> {
            let _ = self.started.send(session);
            self.release.cancelled().await;
            let (tx, rx) = mpsc::channel(1);
            let _ = tx
                .send(Delta::Finished(Box::new(Message::assistant("done"))))
                .await;
            Ok(ModelStream::new(rx))
        }
    }

    #[tokio::test]
    async fn running_session_ids_are_the_sessions_with_a_live_actor() {
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let release = CancellationToken::new();
        let store = Arc::new(MemoryStore::new());
        let first = store.create_session(WorkspaceId::new());
        let second = store.create_session(WorkspaceId::new());
        let runtime = runtime(
            store,
            Arc::new(HoldModel {
                started: started_tx,
                release: release.clone(),
            }),
        );

        assert!(runtime.running_session_ids().await.is_empty());

        runtime
            .submit(first, "one".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        let started = tokio::time::timeout(Duration::from_secs(5), started_rx.recv())
            .await
            .expect("first actor")
            .expect("started channel");
        assert_eq!(started, first);
        assert_eq!(runtime.running_session_ids().await, vec![first]);

        runtime
            .submit(second, "two".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        let started = tokio::time::timeout(Duration::from_secs(5), started_rx.recv())
            .await
            .expect("second actor")
            .expect("started channel");
        assert_eq!(started, second);
        let mut running = runtime.running_session_ids().await;
        running.sort();
        let mut expected = vec![first, second];
        expected.sort();
        assert_eq!(running, expected);

        release.cancel();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if runtime.running_session_ids().await.is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("actors go idle");
    }

    struct FailSource;

    #[async_trait]
    impl ModelSource for FailSource {
        async fn model(
            &self,
            _tools: Arc<ToolRegistry>,
            _workspace: Option<std::path::PathBuf>,
            _mechanism: Option<crate::domain::settings::Mechanism>,
            _mode: AgentMode,
            _choice: ModeOverride,
        ) -> Result<Arc<dyn Model>, ServiceError> {
            Err(ServiceError::BadRequest(
                "opencode_go_api_key is not set".into(),
            ))
        }
    }

    /// Answers with nothing. Enough for a refusal, which happens before any
    /// delta would be read.
    struct Silent;

    /// Answers from a queue of finished messages, then repeats the last one.
    struct Scripted(Mutex<Vec<Message>>);

    #[async_trait]
    impl Model for Scripted {
        async fn generate(
            &self,
            _session: SessionId,
            _transcript: &[Message],
            _cancel: CancellationToken,
        ) -> Result<ModelStream, ModelError> {
            let message = {
                let mut queue = self.0.lock().expect("script");
                if queue.len() > 1 {
                    queue.remove(0)
                } else {
                    queue[0].clone()
                }
            };
            let (tx, rx) = mpsc::channel(1);
            let stream = ModelStream::new(rx);
            let mut message = message;
            message.id = stream.message_id();
            // `try_send`, not `send`: a `send` future that is dropped unawaited
            // never puts anything on the channel, and this adapter answers at once.
            let _ = tx.try_send(Delta::Finished(Box::new(message)));
            Ok(stream)
        }
    }

    #[async_trait]
    impl Model for Silent {
        async fn generate(
            &self,
            _session: SessionId,
            _transcript: &[Message],
            _cancel: CancellationToken,
        ) -> Result<ModelStream, ModelError> {
            let (_tx, rx) = mpsc::channel(1);
            Ok(ModelStream::new(rx))
        }
    }

    /// Refuses one session and grants the rest, so a refusal needs no second
    /// process to produce.
    struct HeldByAnother {
        session: SessionId,
    }

    impl Locks for HeldByAnother {
        fn try_acquire(&self, resource: &Resource, scope: Scope) -> Result<LeaseGuard, LeaseError> {
            if *resource == Resource::Session(self.session) {
                return Err(LeaseError::held(resource, LeaseHolder::new(4812, scope)));
            }
            Ok(LeaseGuard::noop())
        }

        fn holder(&self, resource: &Resource) -> Option<LeaseHolder> {
            (*resource == Resource::Session(self.session))
                .then(|| LeaseHolder::new(4812, Scope::Turn))
        }
    }

    #[tokio::test]
    async fn a_turn_on_a_session_another_process_drives_is_a_conflict() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let runtime = runtime_under(
            store.clone(),
            Arc::new(Silent),
            Arc::new(ToolRegistry::new()),
            Arc::new(HeldByAnother { session }),
        );

        let error = runtime
            .submit(session, "hello".into(), Vec::new(), Vec::new())
            .await
            .expect_err("another process owns the chat");
        let ServiceError::Conflict(message) = error else {
            panic!("a held session is a conflict, got {error:?}");
        };
        assert!(
            message.contains("4812"),
            "the refusal names the holder: {message}"
        );
        assert!(
            runtime.running_session_ids().await.is_empty(),
            "a refused turn starts no actor"
        );
    }

    /// A paused turn keeps its lease, which is what stops a second process
    /// resuming a call this one is still offering to the user.
    ///
    /// Two real `FileLocks` over one temp directory rather than a double, so the
    /// assertion is the one the operating system makes.
    #[tokio::test]
    async fn a_paused_turn_keeps_its_lease_until_the_call_is_answered() {
        let home = std::env::temp_dir().join(format!(
            "robi-runtime-lease-{}",
            uuid::Uuid::now_v7().simple()
        ));
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let tools = ToolRegistry::new();
        tools
            .register(Arc::new(GateTool {
                name: "shell",
                decision: ApprovalDecision::NeedsApproval,
            }))
            .unwrap();
        // One call that needs a decision, then a plain finish for the resume.
        let model = Arc::new(Scripted(Mutex::new(vec![
            Message::assistant_with_tool_calls(
                "run",
                vec![ToolCall::new("shell", serde_json::json!({}))],
            ),
            Message::assistant("done"),
        ])));
        let runtime = runtime_under(
            store.clone(),
            model,
            Arc::new(tools),
            Arc::new(crate::adapters::locks::FileLocks::new(
                &home,
                "sqlite://runtime.db",
            )),
        );
        // A second process, in effect: the same files, no shared refcount.
        let other = crate::adapters::locks::FileLocks::new(&home, "sqlite://runtime.db");
        let resource = Resource::Session(session);

        runtime
            .submit(session, "hello".into(), Vec::new(), Vec::new())
            .await
            .expect("the turn starts");
        let paused = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let messages = store.messages(session).await.unwrap();

                if let Some(index) = robi_core::message::unresolved_turn(&messages) {
                    if runtime.running_session_ids().await.is_empty() {
                        return messages[index].tool_calls[0].id;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn paused for approval");

        assert!(
            other.try_acquire(&resource, Scope::Turn).is_err(),
            "a paused turn still owns the session"
        );

        // Answering the call lets the turn finish, and the lease goes with it.
        runtime
            .decide(session, paused, Some("no".into()))
            .await
            .expect("the decision lands");
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if other.try_acquire(&resource, Scope::Turn).is_ok() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("a finished turn releases the session");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn a_model_that_cannot_be_built_does_not_mark_the_session_running() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let runtime = SerializedChatRuntime::new(AgentFactory {
            locks: Arc::new(MemoryLocks::new()),
            store,
            events: Arc::new(NopSink),
            models: Arc::new(FailSource),
            tools: Arc::new(ToolRegistry::new()),
            config: LoopConfig::default(),
            sessions: None,
            bus: None,
            search: idle_search(),
            settings: None,
            mcp: None,
            originals: None,
            worktrees: None,
        });

        let error = runtime
            .submit(session, "hello".into(), Vec::new(), Vec::new())
            .await
            .unwrap_err();
        assert_eq!(
            error,
            ServiceError::BadRequest("opencode_go_api_key is not set".into())
        );
        assert!(runtime.running_session_ids().await.is_empty());
    }

    struct TitleModel {
        calls: AtomicUsize,
        prompts: Mutex<Vec<String>>,
        fail_user_turns: bool,
    }

    #[async_trait]
    impl Model for TitleModel {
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
            let naming = prompt.contains("Name this conversation");
            self.prompts.lock().expect("prompts").push(prompt);
            self.calls.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = mpsc::channel(1);
            if self.fail_user_turns && !naming {
                let _ = tx
                    .send(Delta::Failed(ModelError::Provider("nope".into())))
                    .await;
            } else {
                let text = if naming {
                    "\"Parser cleanup.\""
                } else {
                    "done"
                };
                let _ = tx
                    .send(Delta::Finished(Box::new(Message::assistant(text))))
                    .await;
            }
            Ok(ModelStream::new(rx))
        }
    }

    struct ChoiceSource {
        seen: Arc<Mutex<Option<(AgentMode, ModeOverride)>>>,
        model: Arc<dyn Model>,
    }

    #[async_trait]
    impl ModelSource for ChoiceSource {
        async fn model(
            &self,
            _tools: Arc<ToolRegistry>,
            _workspace: Option<std::path::PathBuf>,
            _mechanism: Option<crate::domain::settings::Mechanism>,
            mode: AgentMode,
            choice: ModeOverride,
        ) -> Result<Arc<dyn Model>, ServiceError> {
            *self.seen.lock().expect("choice") = Some((mode, choice));
            Ok(Arc::clone(&self.model))
        }
    }

    #[tokio::test]
    async fn a_new_actor_is_built_with_the_session_model_config() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let choice = ModelConfig {
            agent: ModeOverride {
                model: Some("glm-5.2".into()),
                reasoning_effort: Some("high".into()),
            },
            ..ModelConfig::default()
        };
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(MemorySessions::with_model_config(session, choice.clone())),
            workspaces: Arc::new(AnyWorkspace),
            events: None,
            session_cleaner: None,
        });
        let seen = Arc::new(Mutex::new(None));
        let runtime = SerializedChatRuntime::new(AgentFactory {
            locks: Arc::new(MemoryLocks::new()),
            store,
            events: Arc::new(NopSink),
            models: Arc::new(ChoiceSource {
                seen: Arc::clone(&seen),
                model: Arc::new(TitleModel {
                    calls: AtomicUsize::new(0),
                    prompts: Mutex::new(Vec::new()),
                    fail_user_turns: false,
                }),
            }),
            tools: Arc::new(ToolRegistry::new()),
            config: LoopConfig::default(),
            sessions: Some(sessions),
            bus: None,
            search: idle_search(),
            settings: None,
            mcp: None,
            originals: None,
            worktrees: None,
        });

        runtime
            .submit(session, "hello".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        assert_eq!(
            seen.lock().expect("choice").clone(),
            Some((AgentMode::Agent, choice.agent.clone()))
        );
    }

    /// A send to a session that asked for a worktree returns before the tree
    /// exists, and the held text runs once, after the background build.
    #[tokio::test]
    async fn a_worktree_send_is_held_and_runs_once_the_tree_is_ready() {
        use crate::adapters::{
            chat_session::repo::SqliteChatSessionRepository, sqlite,
            workspace::repo::SqliteWorkspaceRepository,
        };
        use crate::domain::chat_session::model::{CreateChatSessionCommand, WorktreeState};
        use crate::domain::workspace::service::WorkspaceService;

        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("worktree-runtime-tests")
            .join("held");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".robi")).unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "test@example.com"],
            &["config", "user.name", "Test"],
            &["commit", "-q", "--allow-empty", "-m", "one"],
        ] {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        std::fs::write(root.join(".robi/sandbox.toml"), "[worktrees]\n").unwrap();
        let root = root.canonicalize().unwrap();

        let url = format!(
            "sqlite://file:robi-held-{}?mode=memory&cache=shared",
            uuid::Uuid::now_v7().simple()
        );
        let pool = Arc::new(sqlite::init_pool(&url).await.unwrap());
        let workspaces = Arc::new(SqliteWorkspaceRepository::new(Arc::clone(&pool)));
        let opened = WorkspaceService {
            repository: workspaces.clone(),
            asset_cleaner: None,
        }
        .open_workspace(root.to_str().unwrap())
        .await
        .unwrap();
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(SqliteChatSessionRepository::new(Arc::clone(&pool))),
            workspaces,
            events: None,
            session_cleaner: None,
        });
        let chat = sessions
            .create_chat_session(CreateChatSessionCommand {
                workspace_id: opened.workspace.id,
                title: Some("held".into()),
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();
        let store = Arc::new(MemoryStore::new());
        store.adopt(chat.id);
        let worktrees = Arc::new(crate::agent::worktree::Worktrees {
            sessions: Arc::clone(&sessions),
            settings: None,
            home: std::env::temp_dir(),
            notes: Default::default(),
            hook_failures: Default::default(),
            change_requests: None,
        });
        let runtime = SerializedChatRuntime::new(AgentFactory {
            locks: Arc::new(MemoryLocks::new()),
            store: store.clone(),
            events: Arc::new(NopSink),
            models: Arc::new(FixedModelSource::new(Arc::new(TitleModel {
                calls: AtomicUsize::new(0),
                prompts: Mutex::new(Vec::new()),
                fail_user_turns: false,
            }))),
            tools: Arc::new(ToolRegistry::new()),
            config: LoopConfig::default(),
            sessions: Some(Arc::clone(&sessions)),
            bus: None,
            search: idle_search(),
            settings: None,
            mcp: None,
            originals: None,
            worktrees: Some(worktrees),
        });

        let outcome = runtime
            .submit(chat.id, "first".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        assert_eq!(outcome, SubmitOutcome::Held);
        // Stored at once, before the build has done anything, so a failed or
        // interrupted setup still leaves it in the transcript.
        let stored = store.messages(chat.id).await.unwrap();
        assert_eq!(stored.len(), 1, "{stored:?}");
        assert_eq!(stored[0].content, "first");
        // A second send during the build is stored too, and one turn answers both.
        let outcome = runtime
            .submit(chat.id, "second".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        assert_eq!(outcome, SubmitOutcome::Held);

        let mut transcript = Vec::new();
        for _ in 0..200 {
            transcript = store.messages(chat.id).await.unwrap();
            if transcript
                .iter()
                .any(|message| message.role == Role::Assistant)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let users: Vec<&str> = transcript
            .iter()
            .filter(|message| message.role == Role::User)
            .map(|message| message.content.as_str())
            .collect();
        assert_eq!(users, vec!["first", "second"], "{transcript:?}");
        let replies = transcript
            .iter()
            .filter(|message| message.role == Role::Assistant)
            .count();
        assert_eq!(replies, 1, "{transcript:?}");
        let row = sessions.get_chat_session(chat.id).await.unwrap();
        let worktree = row.worktree.expect("a worktree");
        assert_eq!(worktree.state, WorktreeState::Ready);
        assert!(std::path::Path::new(&worktree.path).join(".git").exists());
    }

    fn titled_runtime(
        store: Arc<dyn MessageStore>,
        model: Arc<dyn Model>,
        sessions: Arc<ChatSessionService>,
        bus: Arc<EventBus>,
    ) -> SerializedChatRuntime {
        SerializedChatRuntime::new(AgentFactory {
            locks: Arc::new(MemoryLocks::new()),
            store,
            events: Arc::new(NopSink),
            models: Arc::new(FixedModelSource::new(model)),
            tools: Arc::new(ToolRegistry::new()),
            config: LoopConfig::default(),
            sessions: Some(sessions),
            bus: Some(bus),
            search: idle_search(),
            settings: None,
            mcp: None,
            originals: None,
            worktrees: None,
        })
    }

    fn idle_search() -> Arc<dyn crate::agent::web::SearchEngine> {
        Arc::new(IdleSearch)
    }

    struct IdleSearch;

    #[async_trait]
    impl crate::agent::web::SearchEngine for IdleSearch {
        async fn search(
            &self,
            _query: &str,
        ) -> Result<Vec<crate::agent::web::SearchHit>, crate::agent::web::SearchError> {
            Err(crate::agent::web::SearchError(
                "search is not configured".into(),
            ))
        }
    }

    #[tokio::test]
    async fn a_completed_turn_stores_a_title_when_the_session_is_unnamed() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let bus = Arc::new(EventBus::new());
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(MemorySessions::new(session)),
            workspaces: Arc::new(AnyWorkspace),
            events: Some(Arc::clone(&bus)),
            session_cleaner: None,
        });
        let mut subscription = bus.subscribe();
        let model = Arc::new(TitleModel {
            calls: AtomicUsize::new(0),
            prompts: Mutex::new(Vec::new()),
            fail_user_turns: false,
        });
        let runtime = titled_runtime(
            store.clone(),
            model.clone(),
            Arc::clone(&sessions),
            Arc::clone(&bus),
        );

        runtime
            .submit(session, "rename the parser".into(), Vec::new(), Vec::new())
            .await
            .unwrap();

        let named = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(title) = sessions
                    .get_chat_session(session)
                    .await
                    .unwrap()
                    .title
                    .clone()
                {
                    return title;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("title is stored");
        assert_eq!(named, "Parser cleanup");

        // The turn-display updates are `session_updated` too and carry no title.
        // Read frames until the one that names the session.
        let envelope = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let envelope = subscription.recv().await.expect("envelope");
                if envelope.event_type == SESSION_UPDATED && envelope.data.get("title").is_some() {
                    return envelope;
                }
            }
        })
        .await
        .expect("session_updated with a title");
        assert_eq!(envelope.event_type, SESSION_UPDATED);
        assert_eq!(envelope.subject, session.to_string());
        assert_eq!(envelope.data["session_id"], session.to_string());
        assert_eq!(envelope.data["title"], "Parser cleanup");

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if runtime.running_session_ids().await.is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("actor goes idle");

        let prompts = model.prompts.lock().expect("prompts");
        assert!(prompts
            .iter()
            .any(|prompt| prompt.contains("rename the parser")));
        assert_eq!(model.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn an_existing_title_is_not_replaced() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(MemorySessions::named(session, "Kept")),
            workspaces: Arc::new(AnyWorkspace),
            events: None,
            session_cleaner: None,
        });
        let model = Arc::new(TitleModel {
            calls: AtomicUsize::new(0),
            prompts: Mutex::new(Vec::new()),
            fail_user_turns: false,
        });
        let runtime = titled_runtime(
            store,
            model.clone(),
            sessions.clone(),
            Arc::new(EventBus::new()),
        );

        runtime
            .submit(session, "hello".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if runtime.running_session_ids().await.is_empty()
                    && model.calls.load(Ordering::SeqCst) >= 1
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("turn finishes");
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert_eq!(model.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .title
                .as_deref(),
            Some("Kept")
        );
    }

    #[tokio::test]
    async fn a_failed_turn_does_not_name_the_session() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(MemorySessions::new(session)),
            workspaces: Arc::new(AnyWorkspace),
            events: None,
            session_cleaner: None,
        });
        let model = Arc::new(TitleModel {
            calls: AtomicUsize::new(0),
            prompts: Mutex::new(Vec::new()),
            fail_user_turns: true,
        });
        let runtime = titled_runtime(
            store,
            model.clone(),
            sessions.clone(),
            Arc::new(EventBus::new()),
        );

        runtime
            .submit(session, "hello".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if runtime.running_session_ids().await.is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("actor goes idle");
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert_eq!(model.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            sessions.get_chat_session(session).await.unwrap().title,
            None
        );
    }

    #[tokio::test]
    async fn a_manual_compact_rewrites_the_transcript_and_announces_it() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        store.append(session, Message::user("first")).await.unwrap();
        store
            .append(session, Message::assistant("ok"))
            .await
            .unwrap();
        store
            .append(session, Message::user("second"))
            .await
            .unwrap();
        store
            .append(session, Message::assistant("ok2"))
            .await
            .unwrap();
        let bus = Arc::new(EventBus::new());
        let mut subscription = bus.subscribe();
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(MemorySessions::new(session)),
            workspaces: Arc::new(AnyWorkspace),
            events: None,
            session_cleaner: None,
        });
        let runtime = titled_runtime(
            store.clone(),
            Arc::new(TitleModel {
                calls: AtomicUsize::new(0),
                prompts: Mutex::new(Vec::new()),
                fail_user_turns: false,
            }),
            sessions,
            Arc::clone(&bus),
        );

        runtime.compact(session).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if runtime.running_session_ids().await.is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("actor goes idle");

        let messages = store.messages(session).await.unwrap();
        assert!(messages[0].compaction, "the summary is first and marked");
        assert_eq!(messages.len(), 3, "summary plus the kept last turn");
        assert_eq!(messages[1].content, "second");

        let envelope = tokio::time::timeout(Duration::from_secs(5), subscription.recv())
            .await
            .expect("transcript_compacted")
            .expect("envelope");
        assert_eq!(
            envelope.event_type,
            crate::domain::events::TRANSCRIPT_COMPACTED
        );
        assert_eq!(envelope.data["message_id"], messages[0].id.to_string());
    }

    #[tokio::test]
    async fn compact_is_refused_while_the_actor_is_running() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        store.append(session, Message::user("first")).await.unwrap();
        store
            .append(session, Message::assistant("ok"))
            .await
            .unwrap();
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(MemorySessions::new(session)),
            workspaces: Arc::new(AnyWorkspace),
            events: None,
            session_cleaner: None,
        });
        let (started_tx, mut started_rx) = mpsc::unbounded_channel();
        let runtime = titled_runtime(
            store,
            Arc::new(GateModel {
                started: started_tx,
                release: Arc::new(Notify::new()),
                transcripts: Arc::new(Mutex::new(Vec::new())),
                calls: AtomicUsize::new(0),
                in_flight: AtomicUsize::new(0),
                max_in_flight: Arc::new(AtomicUsize::new(0)),
            }),
            sessions,
            Arc::new(EventBus::new()),
        );

        runtime
            .submit(session, "go".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), started_rx.recv())
            .await
            .expect("model started")
            .expect("started channel");

        let error = runtime.compact(session).await.unwrap_err();
        assert_eq!(
            error,
            ServiceError::Conflict("chat session is running".into())
        );

        runtime.stop(session).await.unwrap();
    }

    #[tokio::test]
    async fn compact_with_nothing_to_compact_is_a_conflict() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        // One turn only: the prefix would be empty.
        store.append(session, Message::user("hi")).await.unwrap();
        store
            .append(session, Message::assistant("ok"))
            .await
            .unwrap();
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(MemorySessions::new(session)),
            workspaces: Arc::new(AnyWorkspace),
            events: None,
            session_cleaner: None,
        });
        let runtime = titled_runtime(
            store,
            Arc::new(TitleModel {
                calls: AtomicUsize::new(0),
                prompts: Mutex::new(Vec::new()),
                fail_user_turns: false,
            }),
            sessions,
            Arc::new(EventBus::new()),
        );

        let error = runtime.compact(session).await.unwrap_err();
        assert_eq!(error, ServiceError::Conflict("nothing to compact".into()));
    }

    /// Every read fails, as a settings store whose backing file cannot be read.
    struct FailingSettings;

    #[async_trait]
    impl crate::domain::settings::store::SettingsStore for FailingSettings {
        async fn get(
            &self,
            _key: &str,
        ) -> Result<Option<crate::domain::settings::store::Setting>, ServiceError> {
            Err(ServiceError::Unknown)
        }

        async fn set(&self, _key: &str, _value: String, _secret: bool) -> Result<(), ServiceError> {
            Err(ServiceError::Unknown)
        }

        async fn remove(&self, _key: &str) -> Result<(), ServiceError> {
            Err(ServiceError::Unknown)
        }
    }

    #[tokio::test]
    async fn a_settings_error_leaves_the_slot_idle() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let runtime = SerializedChatRuntime::new(AgentFactory {
            locks: Arc::new(MemoryLocks::new()),
            store,
            events: Arc::new(NopSink),
            models: Arc::new(FixedModelSource::new(Arc::new(TitleModel {
                calls: AtomicUsize::new(0),
                prompts: Mutex::new(Vec::new()),
                fail_user_turns: false,
            }))),
            tools: Arc::new(ToolRegistry::new()),
            config: LoopConfig::default(),
            sessions: None,
            bus: None,
            search: idle_search(),
            settings: Some(Arc::new(FailingSettings)),
            mcp: None,
            originals: None,
            worktrees: None,
        });

        let error = runtime
            .submit(session, "first".into(), Vec::new(), Vec::new())
            .await
            .unwrap_err();
        assert_eq!(error, ServiceError::Unknown);
        // A running slot with no actor would list the session and take the next
        // submit into `pending`, where nothing would ever run it.
        assert!(runtime.running_session_ids().await.is_empty());
        assert_eq!(
            runtime
                .submit(session, "second".into(), Vec::new(), Vec::new())
                .await
                .unwrap_err(),
            ServiceError::Unknown
        );
        tokio::time::timeout(Duration::from_secs(1), runtime.stop(session))
            .await
            .expect("stop returns")
            .unwrap();
    }

    fn display_sessions(session: SessionId) -> Arc<ChatSessionService> {
        Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(MemorySessions::new(session)),
            workspaces: Arc::new(AnyWorkspace),
            events: None,
            session_cleaner: None,
        })
    }

    #[tokio::test]
    async fn a_display_older_than_the_stored_one_is_dropped() {
        let session = SessionId::new();
        let sessions = display_sessions(session);
        let mut slot = super::Slot::default();
        // The submit takes its ticket before it spawns the actor, and the actor
        // takes its own when it goes idle, so the actor's is newer.
        let submit = slot.display_ticket();
        let actor = slot.display_ticket();

        super::store_display(Some(&sessions), session, actor, TurnDisplay::Failed).await;
        super::store_display(Some(&sessions), session, submit, TurnDisplay::Pending).await;

        assert_eq!(
            sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .turn_display,
            TurnDisplay::Failed
        );
    }

    #[tokio::test]
    async fn a_display_newer_than_the_stored_one_is_stored() {
        let session = SessionId::new();
        let sessions = display_sessions(session);
        let mut slot = super::Slot::default();
        // An old actor's idle write, then the next turn's `Pending`, in order.
        let old_actor = slot.display_ticket();
        let next_turn = slot.display_ticket();

        super::store_display(Some(&sessions), session, old_actor, TurnDisplay::Idle).await;
        super::store_display(Some(&sessions), session, next_turn, TurnDisplay::Pending).await;

        assert_eq!(
            sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .turn_display,
            TurnDisplay::Pending
        );
    }

    #[tokio::test]
    async fn a_failed_turn_leaves_the_failed_display() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let sessions = display_sessions(session);
        let runtime = titled_runtime(
            store,
            Arc::new(TitleModel {
                calls: AtomicUsize::new(0),
                prompts: Mutex::new(Vec::new()),
                fail_user_turns: true,
            }),
            Arc::clone(&sessions),
            Arc::new(EventBus::new()),
        );

        runtime
            .submit(session, "hello".into(), Vec::new(), Vec::new())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let row = sessions.get_chat_session(session).await.unwrap();
                if runtime.running_session_ids().await.is_empty()
                    && row.turn_display != TurnDisplay::Pending
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the turn's display is stored");
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert_eq!(
            sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .turn_display,
            TurnDisplay::Failed
        );
    }

    #[tokio::test]
    async fn an_actor_whose_work_a_stop_dropped_puts_the_display_back() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let sessions = display_sessions(session);
        // The decision's submit stored `pending`, then a stop cleared the work
        // before the new actor took it.
        sessions
            .set_turn_display(session, TurnDisplay::Pending)
            .await
            .unwrap();
        let model: Arc<dyn Model> = Arc::new(TitleModel {
            calls: AtomicUsize::new(0),
            prompts: Mutex::new(Vec::new()),
            fail_user_turns: false,
        });
        let store: Arc<dyn MessageStore> = store;
        let agent = robi_core::agent::Agent::new(
            Arc::clone(&store),
            Arc::new(NopSink),
            Arc::clone(&model),
            Arc::new(ToolRegistry::new()),
            LoopConfig::default(),
        );
        let slots = slots_with(
            session,
            super::Slot {
                running: true,
                generation: 1,
                ..super::Slot::default()
            },
        );

        super::run_actor(
            agent,
            model,
            store,
            Some(Arc::clone(&sessions)),
            None,
            Arc::clone(&slots),
            session,
            TurnDisplay::AwaitingApproval,
        )
        .await;

        assert_eq!(
            sessions
                .get_chat_session(session)
                .await
                .unwrap()
                .turn_display,
            TurnDisplay::AwaitingApproval
        );
        let slot = &slots.map.lock().await[&session];
        assert!(!slot.running);
        assert_eq!(slot.last_display, Some(TurnDisplay::AwaitingApproval));
    }

    fn slots_with(session: SessionId, slot: super::Slot) -> Arc<super::Slots> {
        let mut map = std::collections::HashMap::new();
        map.insert(session, slot);
        Arc::new(super::Slots {
            map: tokio::sync::Mutex::new(map),
            idle: Notify::new(),
        })
    }

    #[tokio::test]
    async fn a_settle_from_an_older_actor_keeps_the_lease() {
        let store = Arc::new(MemoryStore::new());
        let session = store.create_session(WorkspaceId::new());
        let store: Arc<dyn MessageStore> = store;
        // Actor 1 read a settled transcript. Actor 2 has since run, paused, and
        // gone idle, keeping the lease.
        let slots = slots_with(
            session,
            super::Slot {
                generation: 2,
                lease: Some(LeaseGuard::noop()),
                ..super::Slot::default()
            },
        );

        super::settle_lease(&store, &slots, session, 1).await;
        assert!(slots.map.lock().await[&session].lease.is_some());

        super::settle_lease(&store, &slots, session, 2).await;
        assert!(slots.map.lock().await[&session].lease.is_none());
    }

    /// Chat session rows for title tests. Message storage stays on `MemoryStore`.
    struct MemorySessions {
        sessions: Mutex<std::collections::HashMap<SessionId, ChatSession>>,
    }

    impl MemorySessions {
        fn new(id: SessionId) -> Self {
            Self::named_option(id, None)
        }

        fn named(id: SessionId, title: &str) -> Self {
            Self::named_option(id, Some(title.to_owned()))
        }

        fn with_model_config(id: SessionId, model_config: ModelConfig) -> Self {
            let sessions = Self::new(id);
            sessions
                .sessions
                .lock()
                .expect("sessions")
                .get_mut(&id)
                .expect("session")
                .model_config = model_config;
            sessions
        }

        fn named_option(id: SessionId, title: Option<String>) -> Self {
            let now = chrono::Utc::now();
            let session = ChatSession {
                deleting_at: None,
                id,
                workspace_id: WorkspaceId::new(),
                title,
                path_rules: crate::domain::chat_session::model::PathRules::default(),
                allow_hosts: Vec::new(),
                mcp_allows: Vec::new(),
                mode: AgentMode::Agent,
                model_config: crate::domain::chat_session::model::ModelConfig::default(),
                turn_display: crate::domain::chat_session::model::TurnDisplay::Idle,
                worktree: None,
                created_at: now,
                updated_at: now,
                last_used_at: now,
                sandbox: Default::default(),
            };
            let mut sessions = std::collections::HashMap::new();
            sessions.insert(id, session);
            Self {
                sessions: Mutex::new(sessions),
            }
        }
    }

    #[async_trait]
    impl ChatSessionRepository for MemorySessions {
        async fn create_chat_session(
            &self,
            _command: CreateChatSessionCommand,
        ) -> Result<ChatSession, ServiceError> {
            Err(ServiceError::Unknown)
        }

        async fn get_chat_session(
            &self,
            id: SessionId,
        ) -> Result<Option<ChatSession>, ServiceError> {
            Ok(self.sessions.lock().expect("sessions").get(&id).cloned())
        }

        async fn list_chat_sessions(
            &self,
            _workspace_id: Option<WorkspaceId>,
        ) -> Result<Vec<ChatSession>, ServiceError> {
            Ok(Vec::new())
        }

        async fn list_unsettled_chat_sessions(&self) -> Result<Vec<ChatSession>, ServiceError> {
            Ok(Vec::new())
        }

        async fn update_chat_session(
            &self,
            command: crate::domain::chat_session::model::UpdateChatSessionCommand,
        ) -> Result<ChatSession, ServiceError> {
            Err(ServiceError::NotFound(command.id.to_string()))
        }

        async fn set_turn_display(
            &self,
            id: SessionId,
            display: crate::domain::chat_session::model::TurnDisplay,
        ) -> Result<(), ServiceError> {
            let mut sessions = self.sessions.lock().expect("sessions");
            let session = sessions
                .get_mut(&id)
                .ok_or_else(|| ServiceError::NotFound(id.to_string()))?;
            session.turn_display = display;
            Ok(())
        }

        async fn set_title_if_unset(
            &self,
            id: SessionId,
            title: String,
        ) -> Result<Option<ChatSession>, ServiceError> {
            let mut sessions = self.sessions.lock().expect("sessions");
            let session = sessions
                .get_mut(&id)
                .ok_or_else(|| ServiceError::NotFound(id.to_string()))?;
            if session.title.is_some() {
                return Ok(None);
            }
            session.title = Some(title);
            session.updated_at = chrono::Utc::now();
            Ok(Some(session.clone()))
        }

        async fn delete_chat_session(&self, id: SessionId) -> Result<(), ServiceError> {
            Err(ServiceError::NotFound(id.to_string()))
        }
    }
}
