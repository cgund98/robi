# State specs

Two [Quint](https://quint-lang.org) specs model the chat state that runs
concurrently: the per-session runtime on the server, and the web shell's copy of
that state. They live in `specs/` at the repository root. Each one states the
properties the chat has to keep, and checks them against many of the orders in
which its steps can run.

| Spec | Models | Code it follows |
|---|---|---|
| `specs/chat_runtime.qnt` | The slot, the actor, the `Turn` lease, and the `turn_display` writes for one session | `crates/robi/src/adapters/chat_runtime.rs` |
| `specs/chat_client.qnt` | One session on screen in the web shell, the server it follows, the SSE stream, and the refetches | `src/state/chatStore.ts`, `src/features/chat/useAgentEvents.ts` |

The TUI has no spec of its own. It calls the same runtime in-process, so the
runtime spec covers it, and it has no SSE stream or fetch merging.

## Running them

Quint 0.35 or later: `brew install quint`, or
`npm i -g @informalsystems/quint`.

```sh
make specs
```

That target typechecks both files, runs every witness test, and simulates the
properties that are expected to hold, 20,000 traces each. Without the sampling
flags, the commands it runs are:

```sh
quint test specs/chat_runtime.qnt --main=current
quint test specs/chat_runtime.qnt --main=unfixed
quint test specs/chat_client.qnt --main=current
quint test specs/chat_client.qnt --main=currentLikely
quint test specs/chat_client.qnt --main=unfixed
quint test specs/chat_client.qnt --main=unfixedLikely
quint run specs/chat_runtime.qnt --main=current --invariant=allInvariants
quint run specs/chat_client.qnt --main=current --invariant=worstHolds
quint run specs/chat_client.qnt --main=currentLikely --invariant=allInvariants
```

To check one property and see a counterexample trace:

```sh
quint run specs/chat_runtime.qnt --main=unfixed --invariant=runningHasActor
```

Add `--mbt` to label each state in the trace with the action that produced it,
and `--out-itf=trace.json` to write the trace to a file.

`quint run` is a random simulator. It samples traces (10,000 by default, raise
it with `--max-samples`) and is not exhaustive. A defect that needs a long,
specific interleaving can slip past it. For that reason each defect below also
has a **witness**: a `run` that drives the exact interleaving and asserts the
bad state. The witnesses are deterministic, and `quint test` runs them. `quint
verify` checks exhaustively up to a bound, but it needs Apalache, which is not
set up here.

## How the code maps to a spec

An `.await` in Rust, or an `await` in TypeScript, is a step boundary: another
task can run between two of them. A block that holds the slot mutex, or a
synchronous store update, is one atomic step. That is the only rule for where a
step ends, and it is why some steps look small.

Choices the code does not control, such as a turn's outcome, a failed settings
read, or which read the server answers first, are action parameters. The `step`
relation picks them with `nondet`, and a witness passes them explicitly.

## The runtime spec

`chat_runtime.qnt` has one chat session. This process (`p1`) owns the slot and
spawns actors. A second process (`p2`) can take the session's lease when it is
free, run a turn, and release it. Requests arrive at any time, including a
decision on a transcript that is not paused, as a stale window would send.

| Spec action | Code |
|---|---|
| `submitInterrupt` | `interrupt_if_running` |
| `submitPrepare` | `session_registry` and `models.model` |
| `submitStartActor`, `decideOrCompactStart` | `start_actor`, `start_decision`, `start_compact` (one critical section) |
| `requestMaxIterations` | `factory.max_iterations().await?` after the lock is dropped |
| `requestSpawn` | `spawn_actor` |
| `requestNoteDisplay` | `note_turn_display(Pending)` |
| `stopLock`, `stopWait` | `stop`: cancel and clear `pending`, then wait for that generation |
| `actorTake` | `run_actor`: take `pending` and mint a token, or clear `running` |
| `actorWork` | `user_input`, `decide_then_resume`, or `compact` |
| `actorWriteDisplay` | `set_turn_display` in the idle tail |
| `actorSettleRead`, `actorSettleLock` | `settle_lease`: read the transcript, then lock and release |

### Properties

| Property | Meaning |
|---|---|
| `oneTurnAtATime` | At most one actor is taking work or running a turn. |
| `runningHasActor` | `running` is set only while an actor exists or is about to be spawned. |
| `pausedKeepsLease` | A turn this process left paused keeps this process's lease. |
| `quietDisplayMatches` | With nothing in flight, `turn_display` is the display of the last finished turn. |
| `runningDisplaysPending` | While a turn runs and no write is about to land, `turn_display` is `pending`. |

### Defects found and fixed

The spec found the four defects below, and all four are fixed. It has three
switches, one per fix. Module `current` turns them all on and is the code as it
is: every property holds there. Module `unfixed` turns them all off and is the
code before the fixes. It keeps a witness for each defect, so the spec still
shows what it catches. Each fix also has a test in
`crates/robi/src/adapters/chat_runtime.rs`.

#### A settings error leaves the slot running with no actor

`start_actor`, `start_decision`, and `start_compact` set `running`, drop the
lock, and then call `max_iterations().await?`. If that read fails they return
the error before spawning the actor. From then on every submit is accepted into
`pending` and never runs, and `stop` waits forever for a generation that never
clears. The only recovery is a restart. Witness: `runningWithoutActorTest`.

Fix (`FIX_SPAWN`): each `start_*` reads `max_iterations` before it takes the
slot lock, so an error leaves the slot idle. Test:
`a_settings_error_leaves_the_slot_idle`.

#### A fast turn leaves `turn_display` stuck at `pending`

`submit` spawns the actor and then writes `Pending`. If the turn ends and the
actor stores its outcome before that write lands, `Pending` overwrites it. Both
front ends draw a `pending` row as running, and nothing corrects it until the
next turn or the startup repair. Witness: `stuckPendingTest`.

#### An old actor's display write lands on a new turn

The idle tail clears `running`, drops the lock, and then stores its display. A
submit in that gap starts a new actor and writes `Pending`, and the old actor's
`idle` lands after it. The row then says `idle` for the whole new turn. Witness:
`idleWhileRunningTest`.

Fix for both display defects (`FIX_DISPLAY`): every display write takes a
ticket from its slot, under the slot lock, in the same critical section as the
`running` change it describes. The write goes through `DisplayOrder`, a lock
for that one session, and is dropped if a newer ticket has already been stored.
The slot map's lock is never held across the write. The spec models this by
making the write part of the locked step, which leaves the row the same. Tests:
`a_display_older_than_the_stored_one_is_dropped`,
`a_display_newer_than_the_stored_one_is_stored`, and
`a_failed_turn_leaves_the_failed_display`.

#### A paused turn can lose its lease

`settle_lease` reads the transcript, then takes the lock and releases the lease
if `running` is clear. A newer actor can start, pause, and go idle between that
read and that lock. The old read said "not paused", so the lease is released
while the transcript waits on approval, and another process can take the session
and resume the call. The window is narrow, and random simulation does not reach
it. Witness: `pausedTurnLosesLeaseTest`.

Fix (`FIX_LEASE`): the actor records its `generation` when it goes idle, and
`settle_lease` releases only if the slot's generation is still that one. A
newer actor settles the lease itself. Test:
`a_settle_from_an_older_actor_keeps_the_lease`.

## The client spec

`chat_client.qnt` has one session, and it is the one on screen. The server is
the runtime with the fixes above, taken as atomic steps, plus the frames it
publishes: `turn_started`, `message_delta`, `message_updated`, `turn_finished`,
and `robi.session.v1.updated`. Frames arrive in order. The stream can drop, and
frames published while it is down are lost. On reconnect the shell reads the
session list and the transcript.

`stop` is two steps, as in the code. `serverStopBegins` takes the slot lock,
cancels the turn's token, and clears `pending`. `serverStopEnds` returns once
that generation is no longer running. Work queued between the two runs on the
same actor, so the stop waits for it as well.

The client keeps what the store keeps: the phase, the session row's
`has_pending_agent` and `turn_display`, whether the transcript shows the
approval card, the failed-turn banner, `stopping`, and the revision stamps
(`pendingRevision`, `turnDisplayRevision`, `messageRevision`, `stopTick`, the
`startFetch` generation, and `streamHydrate`). A read records the revision when
it starts, and the merge keeps a local value stamped after that. Transcript
reads share a flight the way `readTranscript` does. The user can send while a
stop is out, as the Composer allows.

`step` includes stream drops. `stepConnected` leaves them out, so every frame is
delivered once.

### Switches and modules

The spec takes five fix switches and two environment constants.

| Constant | Meaning |
|---|---|
| `FIX_JOIN` | `readTranscript` joins a flight only if nothing was stamped since it started. |
| `FIX_FAILURE` | The banner follows the row: a read or frame with `failed` shows it, `pending` hides it. |
| `FIX_STOP_DISPLAY` | An actor that runs no turn puts back the row's display from before its work was queued. |
| `FIX_STOP_BUTTON` | The reply to a send made while `stopping`, or a `turn_started` frame then, re-enables Stop. |
| `FIX_HYDRATE` | Only the newest reconnect applies its transcript read. |
| `PROMPT_REPLIES` | An HTTP reply reaches the shell before the server publishes anything about the turn it accepted, and a request the user made first reaches the slot lock first. |
| `MAX_DROPS` | How many times the stream may drop. |

`PROMPT_REPLIES` is the realistic case for a local server. A turn's first frame
waits on a provider round trip, and provider errors retry with backoff, while
the reply waits on a local write. With it off, the spec also allows replies
that arrive after the turn they started has ended.

| Module | Fixes | `PROMPT_REPLIES` | `MAX_DROPS` |
|---|---|---|---|
| `current` | all | false | 2 |
| `currentLikely` | all | true | 1 |
| `unfixed` | none | false | 2 |
| `unfixedLikely` | none | true | 1 |

`current` and `currentLikely` are the code. `unfixed` and `unfixedLikely` are
the shell before the fixes, and keep a witness for each defect.

### Properties

A state is **settled** when the stream is connected, every frame has been
delivered, no read or request is in flight, and the server is idle.

| Property | Meaning |
|---|---|
| `runningShown` | While a turn runs and everything has been delivered, the sidebar marks the session running. |
| `approvalShown` | Settled with a call waiting: the approval card shows, and the sidebar marks it awaiting. |
| `failureShown` | Settled, and the last turn that ran failed: the banner shows. |
| `noStaleBanner` | Settled, and the last turn that ran did not fail: no banner. |
| `settledAgrees` | Settled with the phase idle: `has_pending_agent`, `turn_display`, and the approval card match the server. |
| `noLostSend` | A send is never dropped by a stop the user pressed before it. |
| `stopReachable` | While a turn runs that no stop has cancelled, and every frame is delivered, Stop can be pressed. |
| `settledIdle` | Settled: the phase is idle. The watchdog repairs a violation about two seconds later. |

`allInvariants` is every property except `settledIdle`. `worstHolds` is
`allInvariants` without `noLostSend`.

Simulation results, 4 seeds of 25,000 traces per cell. "Witness" means
simulation missed it, but a witness reaches it.

| Property | `current` | `currentLikely` | `unfixed` | `unfixedLikely` |
|---|---|---|---|---|
| `runningShown` | Holds | Holds | Holds | Holds |
| `approvalShown` | Holds | Holds | Violated | Holds |
| `failureShown` | Holds | Holds | Violated | Witness |
| `noStaleBanner` | Holds | Holds | Witness | Violated |
| `settledAgrees` | Holds | Holds | Witness | Holds |
| `noLostSend` | Violated | Holds | Violated | Holds |
| `stopReachable` | Holds | Holds | Violated | Violated |
| `settledIdle` | Violated | Violated | Violated | Holds |

`currentLikely` keeps every property except `settledIdle`, which the watchdog
repairs. `current` also gives up `noLostSend`, which has no fix.

### Defects found

Each defect has a witness in `unfixed` or `unfixedLikely`. Where it is fixed,
`current` or `currentLikely` has a witness that the same interleaving now
passes.

#### A failure is not shown when the stream drops during the turn

The banner came only from the `turn_finished` frame. A failed turn appends
nothing to the transcript, and the row stores `failed` with no message. The
reconnect read the row, but nothing drew a `failed` row, so the user saw an
idle chat with no error. The same happened after a reload or an app restart.
Witness: `failureLostOnDropTest`.

Fixed (`FIX_FAILURE`): a read or frame that says `turn_display == failed`
shows the banner, unless a send since the read started hid it, and `pending`
hides it. The frame's message is kept when there is one; otherwise the banner
says the last turn failed. Witness: `failureShownAfterDropTest` in
`currentLikely`. Store test: "shows the banner for a failed row whose frame
was missed".

#### A failure banner can outlive the next turn

A turn fails, and the user sends again before its `turn_finished` frame
arrives. The send hid the banner, then the frame showed it again. The next
turn completed, and nothing hid the banner. Witness:
`bannerOutlivesNextTurnTest` in `unfixedLikely`.

Fixed by `FIX_FAILURE`: the next turn's `pending` display hides the banner.
Witness: `bannerOutlivesNextTurnTest` in `currentLikely`.

#### Stop is disabled for a turn sent during a stop

The user presses Stop, then sends again before the stop returns. The send
reaches the slot after the stop's lock, so it queues on the actor being
stopped, and that actor runs it. `stop` waits for the actor's generation, so it
returns only when the new turn ends. Stop stayed disabled until then. Witness:
`lateSendRunsWithStopDisabledTest` in `unfixedLikely`.

Fixed (`FIX_STOP_BUTTON`): when a send's reply, or a `turn_started` frame,
arrives while `stopping`, Stop is enabled again, and a second press sends
another stop. The spec needs the reply as well as the frame, because a dropped
stream loses the frame. Witness: `lateSendRunsWithStopDisabledTest` in
`currentLikely`.

#### A stop that drops a decision clears the awaiting mark

A decision on a paused call starts a new actor. If a stop dropped the decision
before the actor took it, the actor had run no turn and stored its initial
display, `idle`. The card still showed, but the sidebar lost its awaiting mark.
A stop that dropped the first send after a failure cleared `failed` the same
way. Witness: `approvalMarkLostOnStopTest` in `unfixed`. The actor takes its
work within microseconds, so a person could not hit this.

Fixed (`FIX_STOP_DISPLAY`): a new actor starts from the display its slot last
stored, or the row's. Witness: `approvalMarkLostOnStopTest` in `current`.
Runtime test: `an_actor_whose_work_a_stop_dropped_puts_the_display_back`.

#### A late 202 can leave the session marked running

The shell's reply handler for a send stamps `has_pending_agent = true`. If
that reply arrives after the turn has finished, and the user pressed stop in
between, the stop's read joined a finish read that was already out. That read
started before the stamp, so the merge kept the stale `true`, and the sidebar
showed the chat as running. Witness: `lateReplyLeavesRunningMarkTest` in
`unfixed`. It needs a reply that arrives after the turn ended.

Fixed (`FIX_JOIN`): a read joins a flight only if nothing was stamped since
the flight started. Witness: `lateReplyClearsRunningMarkTest` in `current`.
The cause is more general: a read is judged by when it started, not when the
server answered it. A counter on the session row, bumped by every display and
running change and carried on each frame and read, would order them by the
server instead.

#### An older reconnect's transcript replaces a newer one

After two drops in a row, each reconnect reads the transcript. The older read
can return last, and its messages replaced the newer ones, clearing the
approval card while the server still waited on the call. Simulation of
`unfixed` finds it under `approvalShown`. It needs two drops close together.

Fixed (`FIX_HYDRATE`): each reconnect bumps `streamHydrate`, and only the
newest applies its transcript. Store test: "keeps the newer reconnect
transcript when the older one returns last".

#### A send during a stop can be dropped

If the send takes the slot lock before the stop does, it interrupts the turn
and queues, and the stop then clears it. The send got a `202` and never runs.
Witness: `lateSendDroppedTest` in `current` and `unfixed`. With
`PROMPT_REPLIES` the stop's lock comes first, and the submit path does more
work before its lock than the stop path, so this is unlikely. It is not fixed.

#### The phase can stay on thinking for about two seconds

The same late 202, without a stop, sets the phase to thinking after the turn
ended. A stream drop during a turn does the same: the reconnect's read can be
answered while the turn still runs, and the `turn_finished` frame is lost. The
watchdog reads the transcript after two quiet seconds and puts it back to
idle. This is a visible lag, not a stuck screen, and it is not fixed. Witness:
`watchdogRepairsLateReplyTest` in `current`.

## What the specs leave out

- More than one session. The slots are independent, and the shared slot mutex
  only matters to a fix that holds it across a write.
- Both title tasks, the one a send starts and the one a completed turn starts,
  compaction's feasibility check, and the startup repair
  (`reconcile_turn_displays`).
- Message content. The client spec tracks only whether the transcript shows a
  call waiting on approval. The order of the loop's own writes, such as a tool
  call and its result message, is covered by `robi-core` tests instead. See
  [A settled call with no result message](../design/core/agent-loop.md#a-settled-call-with-no-result-message).
- The event bus's bounded queue. A full queue drops deltas first, and a dropped
  stream already covers losing a frame.
- The TUI's own view state.

## Keeping them current

A spec only describes the code it was written against. Change the matching spec
in the same change when you edit any of these:

- The slot, actor, or lease logic in `chat_runtime.rs`.
- The merge rules, revision stamps, or frame handlers in `chatStore.ts` and
  `useAgentEvents.ts`.

When the runtime spec finds a new defect, add a switch for its fix, a witness
in `unfixed`, and a test in `current`. When the fix lands, turn the switch on in
`current`.

The client spec follows the same pattern with two environments. A new defect
gets a switch, a witness in `unfixed` or `unfixedLikely`, and, once the fix
lands, the switch on in `current` and `currentLikely` with a witness there.
