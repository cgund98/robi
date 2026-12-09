# Chat runtime

This page defines how a submitted instruction becomes one turn of the agent
loop, and how a newer instruction interrupts the one already running. It is
the design doc for the chat-instruction half of **M2** in the
[roadmap](../../roadmap.md). Read it before writing code in
`crates/robi::domain::chat_message` or `crates/robi::adapters::chat_runtime`.

## What this page does not cover

| Topic | Where it belongs |
|---|---|
| The turn state machine, cancellation inside a model turn, and how a tool call is settled | [agent-loop.md](../core/agent-loop.md) (M0) |
| Schema, migrations, chat-session CRUD, and the message route table | [persistence.md](../persistence/persistence.md) (M2) |
| Provider wire format, retries, and the delta stream | [providers-streaming.md](../providers/providers-streaming.md) (M1) |
| Streaming those deltas to the window | [events-sse.md](events-sse.md) and [chat-ui.md](chat-ui.md). This slice has no SSE |
| Which tools need approval | [path-rules.md](../tools/path-rules.md), [approvals](../../concepts/approvals.md) |
| Naming a chat session from its first message, and the post-turn fallback | [Session title](#session-title) on this page |

## Problem

`Agent::user_input` is safe for one caller. Two overlapping calls on one chat
session both append and both drive the model, and the transcript those calls
leave is not one a provider will accept.

The HTTP handler has to return before the model finishes. A second instruction
typed while the first is in flight has to replace it, not run beside it. An
instruction typed while the transcript is waiting on a tool decision must not
be appended ahead of that decision. The loop already enforces that last rule
inside `user_input`; the runtime has to surface it before it starts a turn.

The agent is not process state. One `Agent` kept for the life of the server
would be shared across chat sessions and would outlive the turn it was driving.

## Decision

`ChatRuntime` is a domain port. `SerializedChatRuntime` implements it. HTTP
talks only to `ChatMessageService`, which checks the chat session and the
instruction, then calls the port. `GET` of the transcript reads `MessageStore`
and does not take the actor lock.

One actor per chat session. That actor is the only `user_input` caller for the
session. Two chat sessions each have an actor, and those actors run at the
same time. They share the factory, not an agent.

The process stores an `AgentFactory`: the message store, the event sink, a
`ModelSource`, the tool registry, and `LoopConfig`. Building the actor calls
`Agent::new` from those pieces. The source is read when the actor starts, so
the agent receives the model and effort that are current then. Each field
resolves on its own: the active mode's session override, then that mode's
setting, then the fallback setting (`model`, `reasoning_effort`), then the
built-in default (`ocg_glm-5.3`, and no effort). The model id's `ocg_`/`ant_`
prefix selects the provider. The agent is moved into
the actor task and dropped when the actor goes idle. The next instruction for
that session builds another actor and another agent from the same factory. One
agent serves every instruction that actor drains before it goes idle.

`robi-api` fills the factory with `SqliteMessageStore`, `BusEventSink`, a
`SettingsModelSource` over the settings store, an empty `ToolRegistry`, and
`LoopConfig::default()`. The empty registry is the fallback for a factory
with no chat session service. When the service is present, the actor builds
a session registry for the stored mode and passes that same registry, the
workspace root, and the mode to `ModelSource::model`. The provider is offered
those tools, and the system prompt is assembled for them at the same time. See
[instructions.md](../core/instructions.md) and [agent-modes.md](../core/agent-modes.md).
The sink publishes each loop event on the in-process bus. The window
follows that stream and still reads the transcript with GET. A tool name the
model emits that is not in that registry fails as `NotFound` inside the loop;
the runtime's approval check still reads whatever the transcript already
contains. The tools themselves are in [tools](../../reference/tools.md).

### Slot

Per session, under one `tokio::sync::Mutex` over a map of `SessionId` to slot:

| Field | Meaning |
|---|---|
| `running` | An actor task exists for this session |
| `pending` | The newest instruction the actor has not taken. A later submit replaces it |
| `cancel` | The token of the `user_input` the actor has entered. `None` until that call starts |

The lock is held across the idle-to-running transition, and across taking
`pending` and storing the new token. It is not held across `user_input` or
across the transcript read. Slots are not removed. One slot per session that
has been submitted to, for the life of the process.

### Submit

```mermaid
stateDiagram-v2
  [*] --> Idle
  Idle --> Running: submit
  Running --> Running: newer instruction cancels and replaces pending
  Running --> Idle: actor finishes and pending is empty
```

`submit` does this, in order:

1. If `running` is set, cancel the stored token when there is one, replace
   `pending` with this instruction, and return `Accepted`. The transcript is
   not read.
2. Otherwise take the lock. If `running` became set while the session registry
   was being built, interrupt as in step 1. If it is still idle, set `running`,
   store the instruction as `pending`, drop the lock, spawn the actor, and
   return `Accepted`.

`Accepted` means the slot holds the instruction. The model has not run.
A transcript that is paused on approval is accepted the same way. `user_input`
rejects each call still waiting, settles those rejections, and then appends
the instruction. An unfinished call the tool would run immediately is settled
the same way, then the instruction is appended.

A blank or whitespace instruction never reaches `submit`.
`ChatMessageService` returns `BadRequest` first, and it also returns
`NotFound` when the chat session row is missing. The web layer maps
`Accepted` to `202` `{ "status": "accepted" }`, `BadRequest` to `400`, and
`NotFound` to `404`. `AwaitingApproval` is still a `SubmitOutcome`, mapped to
`409` with `{ "error": "chat session is awaiting approval" }`. `submit` does
not return it.

### Actor

```mermaid
sequenceDiagram
    participant H as HTTP
    participant R as Runtime
    participant A as Actor
    participant G as Agent

    H->>R: submit "first"
    R->>R: running, pending = first
    R->>A: spawn, Agent::new
    R-->>H: Accepted
    A->>A: take pending, mint token
    A->>G: user_input "first"
    H->>R: submit "second"
    R->>R: cancel token, pending = second
    R-->>H: Accepted
    G-->>A: Cancelled
    A->>G: user_input "second"
    G-->>A: Complete
    A->>A: pending empty, exit
    Note over A,G: Agent drops with the task
```

The actor loops:

1. Take the lock. If `pending` is empty, clear `running` and `cancel` and
   return. The agent drops with the task.
2. Take `pending`, mint a `CancellationToken`, store it on the slot, and drop
   the lock.
3. Call `user_input` with that token.
4. Log `Failed` at warn and any other `TurnOutcome` at debug. When the outcome
   is `Complete`, spawn the fallback title task from
   [Session title](#session-title), then loop. The actor does not wait for that
   task.

Because the token is stored before the lock is dropped, a submit that arrives
during `user_input` cancels that call. A submit that arrives before step 2
finds `cancel` still empty and only replaces `pending`. The replaced text is
never passed to `user_input`.

### What an interrupt leaves in the transcript

The loop owns these outcomes. The runtime depends on them.

- An instruction still sitting in `pending` is replaced. It is never appended.
- Once `user_input` has appended the user message, cancellation during the
  model turn returns `Cancelled` and does not append a partial assistant
  message. The actor then runs the replacement, which appends the newer user
  message. The model's second transcript contains both user messages.
- `user_input` rejects calls that are still waiting on approval, settles those
  rejections, and then appends. Settle maps cancellation during tool execution
  to `Paused`. The actor has already taken the instruction out of `pending`,
  so that text is not retried. The HTTP call already returned `202` if the
  slot was `running` when it was submitted.

The idle path and the running path both accept the instruction. A turn that
is still in flight is cancelled first; the replacement then runs.

### Stop

`stop` cancels the in-flight turn and drops any instruction that has not
started. It does not queue a replacement.

1. If the slot is missing or `running` is false, return. The session is
   already idle.
2. Cancel the stored token when there is one, and clear `pending`.
3. Wait until that actor has cleared `running`. The wait is for the
   generation that was running when `stop` was called. A later actor does
   not hold this call, but work queued on this actor after step 2 does.

The HTTP handler returns after that wait. `POST /chat_sessions/{id}/stop`
is `202` `{ "status": "stopped" }`. A missing session is `404`. Stopping an
idle session is the same `202`.

A user message already appended stays. A partial assistant message is not
appended. An instruction still in `pending` is discarded and is never
appended.

The composer is not locked during a stop. A submit that reaches the slot after
the stop's lock queues on the same actor and runs, and the stop waits for it,
because the wait is for the generation, not the turn. The web shell disables
Stop while its stop request is out, and turns it back on when a send's reply,
or a `turn_started` frame, arrives in that time, since that turn is one the
stop did not cancel. A second stop cancels it. A submit that takes the slot
lock before the stop does is dropped with the rest of `pending`. A client
sends the stop first, and the stop path does less before its lock, so this
needs the submit to overtake it.

### Session title

A chat session is named from its first message, so the sidebar row is filled in
while the first turn is still running. A second task names the session after a
completed turn, for the cases the first one cannot cover.

#### From the first message

`ChatMessageService::submit_instruction` spawns a `SessionNamer` when the
session row it already read has no title and the runtime answered `Accepted` or
`Held`. That method is what both front ends call, so the web route and the
terminal behave the same. The spawn is detached: the route answers `202` at the
same point whether the naming call is fast, slow, or failed.

`SessionNamer` (`crates/robi/src/domain/chat_session/naming.rs`) is the port;
`SessionTitler` (`crates/robi/src/adapters/session_title.rs`) implements it. The
adapter reads the row again, which catches a title a rename stored in the
meantime, then asks the model and writes.

The model is the global default, not the session's: `ModelSource::default_model`,
which resolves the `model` and `reasoning_effort` settings and falls back to the
default model. A session's mode and its per-mode override are skipped, so the
name does not follow the chat's model choice. The naming model is built with no
tools and an empty system prompt, so it needs no workspace and assembles no
prompt; every provider adapter omits an empty system prompt.

The call is `Model::generate` with one user message: the naming instruction plus
an excerpt of the user's text, at most 1_500 characters, and no assistant line.
It uses a fresh session id, so the provider conversation header is not the chat's
id. The prompt and the reply are not appended to the transcript. The reply's
first line is the title, with wrapping quotes and a trailing period removed, and
it is cut at 200 characters. An empty reply is not written.

Nothing awaits the task, so the call is bounded at 15 seconds. A provider that
stops answering loses the name rather than the task.

A blank instruction, which is an image-only send, names nothing: there is no text
to build a title from. The fallback reads the transcript instead.

#### After a completed turn

When `user_input` returns `Complete` and the title is still null, the actor
spawns the same ask with the session's own model and the transcript. This is the
fallback for a naming call that had no text, failed, or timed out, and it is the
only path for a session whose first turn was the one that named it. It reads the
first non-empty user message, not the last, so a later turn does not rename the
session after something it only just mentioned. A cancelled, paused, or failed
turn does not name the session. If the title is still null after that, the next
completed turn tries again.

#### What both write

The write is `UPDATE ... WHERE title IS NULL`. It moves `updated_at` and leaves
`last_used_at` alone. A rename that lands while the model is answering keeps the
renamed title. Two clients sending in the same instant can both find the title
null and both ask; the second write lands on a titled row and does nothing.

After the row is stored, the task publishes `robi.session.v1.updated` with the
new title on the bus. The web shell applies the carried title without a refetch,
and the terminal reloads its session list. Neither holds a turn: the title task
takes no lease and owns no slot.

## Interfaces

`ChatRuntime` (`crates/robi/src/domain/chat_message/runtime.rs`):

```text
submit(session, instruction) -> Result<SubmitOutcome, ServiceError>
running_session_ids() -> Vec<SessionId>
decide(session, call, reject) -> Result<(), ServiceError>
stop(session) -> Result<(), ServiceError>
```

`SubmitOutcome` is `Accepted` or `AwaitingApproval`.
`running_session_ids` is the sessions whose slot has `running` set. Idle
slots stay in the map and are left out. Nothing about this list is written
to the database.

`ChatMessageService` checks the instruction and the chat session, then calls
`submit`, `stop`, `MessageStore::messages`, or `MessageStore::message`.
`list_messages` and `get_message` do not call the runtime. `get_message`
loads that id through `MessageStore::message`.
Chat session responses copy `running_session_ids` into `has_pending_agent` on
each returned session. Get and list are the reads the window uses; create and
rename return the same field from the same snapshot. The same responses carry
`turn_display`. Accepting a message or a tool decision stores `pending` and
publishes `robi.session.v1.updated` with that value. When the actor goes idle,
`Complete` and `Cancelled` store `idle`, `Paused` stores `awaiting_approval`,
and `Failed` stores `failed`. That write happens after the actor clears its
running slot, and it publishes the same event. The
loop does not read the column.

An actor that runs no turn, because a stop dropped its work before the actor
took it, stores the display it started from. A new actor starts from the
display the slot's last actor stored, or the row's when no actor of this
process has gone idle on the session, read before the slot lock. `pending` is
never a starting point. So a stop that drops a decision leaves the row on
`awaiting_approval`, and one that drops the first send after a failure leaves
it on `failed`, instead of storing `idle` over them.

These writes happen after the slot lock is dropped, so two of them could land
in either order: a submit's `pending` after the actor stored the outcome of
the turn it started, or an old actor's display after the next turn wrote
`pending`. Each write takes a ticket from its slot under the slot lock, in the
same critical section as the `running` change it describes. It is stored
through a lock for that session alone, and dropped if a newer ticket has
already been stored, so the row always ends at the newest transition. The
slot map's lock is not held across the write.

Each of those writes also settles the row, since `pending` is the only display
written while a turn runs. That is what keeps the startup repair down to the
sessions a killed process was mid-turn in. See
[parallel-front-ends.md](parallel-front-ends.md) and
[persistence.md](../persistence/persistence.md).

`AgentFactory` (`crates/robi/src/adapters/chat_runtime.rs`) holds:

| Field | Role |
|---|---|
| `store` | `Arc<dyn MessageStore>` shared by every actor |
| `events` | `Arc<dyn EventSink>` |
| `models` | `Arc<dyn ModelSource>`, read when an actor starts |
| `tools` | `Arc<ToolRegistry>`. Used when `sessions` is absent. A session actor builds its own registry for the stored mode |
| `config` | `LoopConfig`, copied into each agent |
| `sessions` | `Option<Arc<ChatSessionService>>`. The title task reads and writes the row. Absent in tests that do not name sessions |
| `bus` | `Option<Arc<EventBus>>`. Publishes core agent events; the session service publishes `robi.session.v1.updated` with the new `title` after a rename is stored |

`submit` builds the session tool registry for the stored mode and reads that
mode's override, then asks `models` for a model with that registry, mode, and
choice, before it marks the session running. `start_actor`, `start_decision`,
and `start_compact` also read `max_iterations` from settings before they take
the slot lock. An error there leaves the slot idle; read after the slot was
marked running, it would leave a running slot with no actor, which accepts
every later submit and never runs it. `build` receives both. A missing
session, a missing key, an unknown model, or a bad effort returns the error
and leaves the slot idle. An actor that is already running keeps its model
and its tools; the instruction replaces the pending one. A mode or choice
changed while it runs applies to the next actor. Path rules are
reloaded on each tool call, so a `PATCH` applies to the next call without
starting a new actor.

`SerializedChatRuntime` stores the factory and the slot map. It does not store
an `Agent`.

The composition root is `robi-api`. It loads the settings store from
[persistence.md](../persistence/persistence.md#settings) and passes a `SettingsModelSource`
to the factory.

## Rejected alternatives

1. **One `Agent` on the process, shared by every session.** Rejected. Sessions
   would share a turn, and the agent would outlive the actor that should own
   it. The factory is the process state.
2. **A new `Agent` on every `user_input` inside a busy actor.** Rejected. The
   agent is ephemeral to the actor. The actor builds one when it starts and
   drops it when it goes idle.
3. **A queue of every instruction.** Rejected. Latest wins. An instruction that
   has not started is replaced, and the replaced text is not run.
4. **The actor inside `robi-core`.** Rejected. Core stays the loop and its four
   traits. The runtime is an adapter over `user_input`.
5. **Holding the HTTP request until the turn finishes.** Rejected. `202` means
   the actor has the instruction.
6. **SSE as the transcript read.** Rejected. `GET` reads the persisted
   transcript, including while a turn is writing it. Live updates are the
   stream in [events-sse.md](events-sse.md).
7. **One actor for the whole process.** Rejected. Serialization is per chat
   session. Two sessions run concurrently.

## Failure modes

- Two idle submits that both pass the approval read: the lock lets one set
  `running` and spawn. The other sees `running` and becomes `pending`. One
  actor, one `user_input` at a time.
- A submit that lands before the actor stores a token replaces `pending` and
  has nothing to cancel. The actor then takes the newer text. The older text
  never starts.
- A submit while a turn is in flight returns `202`, cancels that turn, and
  leaves the replacement in `pending`. The user message already appended
  stays.
- A stop while a turn is in flight cancels that turn, drops `pending`, and
  returns after the actor exits. The user message already appended stays.
  Stopping an idle session returns `202` and changes nothing.
- `decide` while the actor is running returns `409`. While idle, it approves
  or rejects that call and resumes the turn.
- A submit while idle and awaiting approval is `202`. The actor rejects the
  pending calls, records those rejections, and then appends the instruction.
- A submit whose `user_input` then returns `Paused` was already accepted. The
  text is not appended and is not put back in `pending`.
- A store error while reading the transcript for the approval check is
  `NotFound` or `Unknown`. The instruction is not stored. A SQL failure is
  logged; the client sees the fixed `Unknown` message.
- Starting an actor, starting or resuming a turn, and the actor going idle
  are logged at info. Replacing a pending instruction is logged at info. The
  instruction text is not logged. Stopping a running actor is logged at info
  when the stop is requested and again when that actor has exited.
- A tool decision is logged at info with the call id and whether it was an
  approval. The rejection reason is not logged. A decision while the actor is
  running is logged at warn. A settle that fails is logged at error.
- Building the session model is logged at error when it fails. Preparing the
  actor is logged at info with the mode.
- `user_input` returning `Complete`, `Paused`, or `Cancelled` is logged at
  info. `Failed` is logged at error. The actor then takes the next `pending`
  instruction, or exits if there is none. The HTTP response was already `202`.
  A failed turn is not titled.
- An accepted instruction is logged at info with the session id. The
  instruction text is not logged.
- A title that is stored is logged at info. A title estimate that fails, or an
  empty reply, is logged or ignored. The turn's outcome is unchanged and the
  title stays null.
- A title that is already stored is not replaced, and the model is not asked.
- The actor is a detached task. Process shutdown drops it. A restart has no
  slots. The next submit builds a new actor. A transcript that is waiting on
  approval is rejected by that submit and then the new instruction runs.
- `GET` during a write is a normal SQLite read. It does not wait on the actor.
- A settings read that fails before an actor starts returns the error. The
  slot stays idle, so the next submit tries again and `stop` returns at once.
- A `turn_display` write older than the one already stored is dropped and
  logged at debug.
- A stop that drops all of a new actor's work leaves the row on the display it
  had before that work was queued.

## Testing

- `SerializedChatRuntime` with a model that blocks until released: two
  overlapping submits run one `user_input` at a time, the first turn observes
  cancel, and the second transcript contains both the original user message
  and the newer instruction.
- `stop` on that same blocked model returns only after the actor is idle.
  The transcript keeps the user message and has no assistant message. A
  second `stop` on the idle session returns immediately.
- A transcript with a pending tool call whose tool needs approval is accepted.
  The call is rejected, that rejection is stored before the instruction, and
  the tool does not run. A pending call the tool would run immediately is
  accepted; the tool runs, then the instruction is appended.
- `ChatMessageService` with a fake `ChatRuntime`: a blank instruction is
  `BadRequest` and the runtime is not called; a missing chat session is
  `NotFound` for submit, list, and get; a real instruction is passed through
  and list reads the store. Get returns the message with that id, and a
  missing message id is `NotFound`.
- A settings store whose reads fail: submit returns the error, no session is
  listed as running, a second submit fails the same way, and `stop` returns.
- Display tickets: a write with an older ticket than the stored one is
  dropped, and a newer one is stored. A turn that fails leaves `failed`.
- An actor whose work a stop cleared, started from `awaiting_approval`, stores
  `awaiting_approval` and records it on the slot.
- `settle_lease` called for an older generation than the slot's keeps the
  lease; called for the slot's own generation, it releases it.
- A completed turn on an unnamed session stores the model's title and publishes
  `robi.session.v1.updated`. A session that already has a title does not ask the model
  again. A failed turn leaves the title null.
- A send on an unnamed session calls the namer while the send has already
  returned: the test parks the fake namer and asserts `submit_instruction`
  answers. A titled session, an image-only send, and an `AwaitingApproval`
  outcome call nothing; a `Held` send does name.
- `SessionTitler` stores the title and a subscriber to the bus receives
  `robi.session.v1.updated` carrying it. A titled session is not asked again.
- The naming prompt carries the user text and no `Assistant:` line, and the
  fallback takes the first non-empty user message. A model that does not answer
  is given up on at the limit.
- `default_choice` reads the global `model` and `reasoning_effort` and skips a
  mode key and a session override.
