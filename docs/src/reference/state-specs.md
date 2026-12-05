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
quint test specs/chat_client.qnt
quint run specs/chat_runtime.qnt --main=current --invariant=allInvariants
quint run specs/chat_client.qnt --invariant=runningShown
quint run specs/chat_client.qnt --step=stepConnected --invariant=approvalShown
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

The client keeps what the store keeps: the phase, the session row's
`has_pending_agent` and `turn_display`, whether the transcript shows the
approval card, the failed-turn banner, and the revision stamps
(`pendingRevision`, `turnDisplayRevision`, `messageRevision`, `stopTick`, and
the `startFetch` generation). A read records the revision when it starts, and
the merge keeps a local value stamped after that. Transcript reads share a
flight the way `readTranscript` does: a read made while one is out joins it and
gets its result.

`step` includes stream drops. `stepConnected` leaves them out, so every frame is
delivered once.

### Properties

A state is **settled** when the stream is connected, every frame has been
delivered, no read or request is in flight, and the server is idle.

| Property | Meaning | Holds in simulation |
|---|---|---|
| `runningShown` | While a turn runs and everything has been delivered, the sidebar marks the session running. | Yes |
| `approvalShown` | Settled with a call waiting: the approval card shows, and the sidebar marks it awaiting. | Without stream drops |
| `failureShown` | Settled after a failed turn the user has not answered: the banner shows. | Without stream drops |
| `settledAgrees` | Settled with the phase idle: `has_pending_agent`, `turn_display`, and the approval card match the server. | No |
| `settledIdle` | Settled: the phase is idle. | No, and the watchdog repairs it |

### Defects found

#### A failure is not shown when the stream drops during the turn

The banner comes only from the `turn_finished` frame. The reconnect reads the
session and the transcript, and the row says `failed`, but neither front end
draws a `failed` row. The user sees an idle chat with no error. Witness:
`failureLostOnDropTest`. Possible fix: set the banner when a read returns
`turn_display == failed` for a session whose banner was not cleared by a send.

#### A late 202 can leave the session marked running

The shell's reply handler for a send stamps `has_pending_agent = true`. If that
reply arrives after the turn has finished, and the user pressed stop in between,
the read the stop makes joins a finish read that was already out. That read
started before the stamp, so the merge keeps the stale `true`. The phase is
idle, so the watchdog does not run, and the sidebar shows the chat as running
until something else refetches it. Witness: `lateReplyLeavesRunningMarkTest`.
With stream drops there are more ways to reach the same stale row, and one of
them also leaves the approval card's chat marked running (`approvalShown`).

The cause is general. A read is judged by when it started, not when the server
answered it, and a joined read takes on the older start. A read that started
before a local write but was answered after it is thrown away, even though it is
newer. The fix is an order the server owns: a counter on the session row, bumped
by every `turn_display` and running change and carried on each frame and read,
so the client keeps whichever value has the higher counter.

#### The phase can stay on thinking for about two seconds

The same late 202, without a stop, sets the phase to thinking after the turn
ended. The watchdog reads the transcript after two quiet seconds and puts it
back to idle. This is a visible lag, not a stuck screen. Witness:
`watchdogRepairsLateReplyTest`.

## What the specs leave out

- More than one session. The slots are independent, and the shared slot mutex
  only matters to a fix that holds it across a write.
- The title task, path locks, compaction's feasibility check, and the startup
  repair (`reconcile_turn_displays`).
- Message content. The client spec tracks only whether the transcript shows a
  call waiting on approval.
- The event bus's bounded queue. A full queue drops deltas first, and a dropped
  stream already covers losing a frame.
- The TUI's own view state.

## Keeping them current

A spec only describes the code it was written against. Change the matching spec
in the same change when you edit any of these:

- The slot, actor, or lease logic in `chat_runtime.rs`.
- The merge rules, revision stamps, or frame handlers in `chatStore.ts` and
  `useAgentEvents.ts`.

When the spec finds a new defect, add a switch for its fix, a witness in
`unfixed`, and a test in `current`. When the fix lands, turn the switch on in
`current`.
