// -*- mode: Bluespec; -*-
//
// The per-session chat runtime: `SerializedChatRuntime` in
// crates/robi/src/adapters/chat_runtime.rs.
//
// One chat session. This process ("p1") runs the slot, its actors, and the
// HTTP-side calls (submit, decide, compact, stop). Another process ("p2") can
// take the session's `Turn` lease when it is free, drive a turn, and release
// it. Every `.await` in the Rust code is a step boundary here, because another
// task can run between two awaits; a step that holds the slot mutex is atomic.
//
// The three FIX_* constants switch on the fix for each defect the spec found.
// Module `current` (all true) is the code as it is. Module `unfixed` (all
// false) is the code before the fixes, kept with a witness for each defect so
// the spec shows what it catches. See docs/src/reference/state-specs.md.
module chatRuntime {
  // Read `max_iterations` before `running` is set, so a settings error cannot
  // leave a running slot with no actor.
  const FIX_SPAWN: bool
  // `settle_lease` releases only for the actor generation that read the
  // transcript.
  const FIX_LEASE: bool
  // `turn_display` is written inside the same slot critical section as the
  // `running` transition it describes.
  const FIX_DISPLAY: bool

  // Work an actor can take from `pending`.
  pure val NONE = "none"
  pure val WORK_KINDS = Set("instruction", "decision", "compact")

  // TurnDisplay values.
  pure val DISPLAYS = Set("idle", "pending", "awaiting_approval", "failed")

  type Actor = {
    gen: int,
    // take | work | writeDisplay | settleRead | settleLock
    pc: str,
    work: str,
    // The display the actor will store when it goes idle.
    display: str,
    // What `settle_lease` read from the transcript.
    seenPaused: bool,
  }

  type Request = {
    // submit | decide | compact | stop
    kind: str,
    pc: str,
    // The generation this request started (submit/decide/compact) or waits on (stop).
    gen: int,
  }

  // ---- slot (under the tokio mutex) ----
  var running: bool
  var pending: str
  var hasCancel: bool
  var cancelled: bool
  var generation: int

  // ---- the OS lease on the session: none | p1 | p2 ----
  var leaseOwner: str

  // ---- persisted state ----
  // The transcript has an unfinished tool call (`unresolved_turn` is Some).
  var paused: bool
  // Which process's turn left it paused.
  var pausedBy: str
  // `chat_sessions.turn_display`.
  var displayRow: str
  // The display the last finished piece of work should leave. What the row
  // must say once everything is quiet.
  var lastDisplay: str

  // ---- tasks ----
  var actors: int -> Actor
  var requests: int -> Request
  var nextId: int

  // ------------------------------------------------------------------
  // helpers

  def displayOf(outcome: str): str =
    if (outcome == "paused") "awaiting_approval"
    else if (outcome == "failed") "failed"
    else "idle"

  def liveActors: Set[int] =
    actors.keys().filter(a => actors.get(a).pc == "take" or actors.get(a).pc == "work")

  def setRequest(id: int, r: Request): int -> Request = requests.put(id, r)
  def dropRequest(id: int): int -> Request =
    requests.keys().exclude(Set(id)).mapBy(k => requests.get(k))
  def dropActor(id: int): int -> Actor =
    actors.keys().exclude(Set(id)).mapBy(k => actors.get(k))

  // `replace_pending`: cancel the stored token and put the new instruction in
  // `pending`. Used by submit while the slot is running.
  action replacePending = all {
    cancelled' = (cancelled or hasCancel),
    pending' = "instruction",
  }

  // ------------------------------------------------------------------
  // init

  action init = all {
    running' = false,
    pending' = NONE,
    hasCancel' = false,
    cancelled' = false,
    generation' = 0,
    leaseOwner' = "none",
    paused' = false,
    pausedBy' = "none",
    displayRow' = "idle",
    lastDisplay' = "idle",
    actors' = Map(),
    requests' = Map(),
    nextId' = 0,
  }

  // ------------------------------------------------------------------
  // HTTP-side calls start

  action startRequest(kind: str, pc: str): bool = all {
    requests' = requests.put(nextId, { kind: kind, pc: pc, gen: 0 }),
    nextId' = nextId + 1,
    running' = running, pending' = pending, hasCancel' = hasCancel,
    cancelled' = cancelled, generation' = generation, leaseOwner' = leaseOwner,
    paused' = paused, pausedBy' = pausedBy, displayRow' = displayRow,
    lastDisplay' = lastDisplay, actors' = actors,
  }

  action userSubmits = startRequest("submit", "interrupt")
  // A client can send a decision while the transcript is not paused (a stale
  // window); the runtime then fails the resume.
  action userDecides = startRequest("decide", "check")
  action userCompacts = startRequest("compact", "check")
  action userStops = startRequest("stop", "lock")

  // Everything a request step leaves alone unless it says otherwise.
  action keepSlot = all {
    running' = running, pending' = pending, hasCancel' = hasCancel,
    cancelled' = cancelled, generation' = generation, leaseOwner' = leaseOwner,
  }
  action keepStore = all {
    paused' = paused, pausedBy' = pausedBy, displayRow' = displayRow,
    lastDisplay' = lastDisplay,
  }

  // ------------------------------------------------------------------
  // submit (`ChatRuntime::submit`)

  // `interrupt_if_running`: under the lock.
  action submitInterrupt(id: int): bool = {
    val r = requests.get(id)
    all {
      r.kind == "submit", r.pc == "interrupt",
      if (running) all {
        replacePending,
        running' = running, hasCancel' = hasCancel, generation' = generation,
        leaseOwner' = leaseOwner,
        paused' = paused, pausedBy' = pausedBy, lastDisplay' = lastDisplay,
        if (FIX_DISPLAY) all {
          // Written in the same critical section.
          displayRow' = "pending",
          requests' = dropRequest(id),
        } else all {
          displayRow' = displayRow,
          requests' = setRequest(id, r.with("pc", "noteDisplay")),
        },
      } else all {
        keepSlot, keepStore,
        requests' = setRequest(id, r.with("pc", "prepare")),
      },
      actors' = actors, nextId' = nextId,
    }
  }

  // `session_registry` and `models.model`: awaits that may fail (missing
  // session, missing key). A failure returns the error with the slot idle.
  action submitPrepare(id: int, ok: bool): bool = {
    val r = requests.get(id)
    all {
      r.kind == "submit", r.pc == "prepare",
      keepSlot, keepStore,
      requests' = if (ok) setRequest(id, r.with("pc", "startActor")) else dropRequest(id),
      actors' = actors, nextId' = nextId,
    }
  }

  // `start_actor`: under the lock. Also covers the `actor_running` recheck,
  // which reaches the same branch.
  action submitStartActor(id: int, settingsOk: bool): bool = {
    val r = requests.get(id)
    all {
      r.kind == "submit", r.pc == "startActor",
      if (running) all {
        replacePending,
        running' = running, hasCancel' = hasCancel, generation' = generation,
        leaseOwner' = leaseOwner,
        paused' = paused, pausedBy' = pausedBy, lastDisplay' = lastDisplay,
        if (FIX_DISPLAY) all {
          displayRow' = "pending",
          requests' = dropRequest(id),
        } else all {
          displayRow' = displayRow,
          requests' = setRequest(id, r.with("pc", "noteDisplay")),
        },
      } else if (leaseOwner == "p2") all {
        // `take_turn` refused: Conflict naming the other pid.
        keepSlot, keepStore,
        requests' = dropRequest(id),
      } else startSlot(id, r, "instruction", settingsOk),
      actors' = actors, nextId' = nextId,
    }
  }

  // The shared tail of start_actor / start_decision / start_compact once the
  // slot is idle and the lease is ours or free.
  action startSlot(id: int, r: Request, work: str, settingsOk: bool): bool = all {
    leaseOwner' = "p1",
    hasCancel' = hasCancel,
    cancelled' = cancelled,
    paused' = paused, pausedBy' = pausedBy, lastDisplay' = lastDisplay,
    if (FIX_SPAWN) all {
      // max_iterations was read before the lock; only the outcome of that read
      // is applied here. A failure leaves the slot as it was.
      if (settingsOk) all {
        running' = true,
        generation' = generation + 1,
        pending' = work,
        displayRow' = if (FIX_DISPLAY) "pending" else displayRow,
        requests' = setRequest(id, r.with("pc", "spawn").with("gen", generation + 1)),
      } else all {
        running' = running, generation' = generation, pending' = pending,
        displayRow' = displayRow,
        requests' = dropRequest(id),
      },
    } else all {
      running' = true,
      generation' = generation + 1,
      pending' = work,
      displayRow' = if (FIX_DISPLAY) "pending" else displayRow,
      requests' = setRequest(id, r.with("pc", "maxIterations").with("gen", generation + 1)),
    },
  }

  // `self.factory.max_iterations().await?` after the lock is dropped. As the
  // code stands, an error here returns with `running` set and no actor.
  action requestMaxIterations(id: int, settingsOk: bool): bool = {
    val r = requests.get(id)
    all {
      r.pc == "maxIterations",
      keepSlot, keepStore, actors' = actors, nextId' = nextId,
      requests' = if (settingsOk) setRequest(id, r.with("pc", "spawn")) else dropRequest(id),
    }
  }

  // `spawn_actor`: the actor task now exists.
  action requestSpawn(id: int): bool = {
    val r = requests.get(id)
    all {
      r.pc == "spawn",
      keepSlot, keepStore,
      actors' = actors.put(nextId, {
        gen: r.gen, pc: "take", work: NONE, display: "idle", seenPaused: false,
      }),
      nextId' = nextId + 1,
      requests' = if (FIX_DISPLAY) dropRequest(id) else setRequest(id, r.with("pc", "noteDisplay")),
    }
  }

  // `note_turn_display(Pending)` after the lock is dropped.
  action requestNoteDisplay(id: int): bool = {
    val r = requests.get(id)
    all {
      r.pc == "noteDisplay",
      keepSlot,
      paused' = paused, pausedBy' = pausedBy, lastDisplay' = lastDisplay,
      displayRow' = "pending",
      requests' = dropRequest(id),
      actors' = actors, nextId' = nextId,
    }
  }

  // ------------------------------------------------------------------
  // decide and compact: refused while running, otherwise the same start path.

  // `actor_running` check, then the awaits that build the model.
  action decideOrCompactCheck(id: int, ok: bool): bool = {
    val r = requests.get(id)
    all {
      r.kind == "decide" or r.kind == "compact", r.pc == "check",
      keepSlot, keepStore,
      requests' = if (running or not(ok)) dropRequest(id)
                  else setRequest(id, r.with("pc", "startActor")),
      actors' = actors, nextId' = nextId,
    }
  }

  // `start_decision` / `start_compact`: under the lock.
  action decideOrCompactStart(id: int, settingsOk: bool): bool = {
    val r = requests.get(id)
    all {
      r.kind == "decide" or r.kind == "compact", r.pc == "startActor",
      if (running or leaseOwner == "p2") all {
        keepSlot, keepStore, requests' = dropRequest(id),
      } else startSlot(id, r, if (r.kind == "decide") "decision" else "compact", settingsOk),
      actors' = actors, nextId' = nextId,
    }
  }

  // ------------------------------------------------------------------
  // stop

  // Under the lock: cancel, drop pending, remember the generation.
  action stopLock(id: int): bool = {
    val r = requests.get(id)
    all {
      r.kind == "stop", r.pc == "lock",
      if (not(running)) all {
        keepSlot, requests' = dropRequest(id),
      } else all {
        running' = running, hasCancel' = hasCancel, generation' = generation,
        leaseOwner' = leaseOwner,
        cancelled' = (cancelled or hasCancel),
        pending' = NONE,
        requests' = setRequest(id, r.with("pc", "wait").with("gen", generation)),
      },
      keepStore, actors' = actors, nextId' = nextId,
    }
  }

  // Wakes when that generation is no longer running.
  action stopWait(id: int): bool = {
    val r = requests.get(id)
    all {
      r.kind == "stop", r.pc == "wait",
      not(running and generation == r.gen),
      keepSlot, keepStore, actors' = actors, nextId' = nextId,
      requests' = dropRequest(id),
    }
  }

  // ------------------------------------------------------------------
  // the actor (`run_actor`)

  // Under the lock: take `pending` and mint a token, or go idle.
  action actorTake(id: int): bool = {
    val a = actors.get(id)
    all {
      a.pc == "take",
      if (pending == NONE) all {
        running' = false,
        hasCancel' = false,
        cancelled' = false,
        pending' = pending,
        generation' = generation,
        leaseOwner' = leaseOwner,
        paused' = paused, pausedBy' = pausedBy, lastDisplay' = lastDisplay,
        if (FIX_DISPLAY) all {
          displayRow' = a.display,
          actors' = actors.put(id, a.with("pc", "settleRead")),
        } else all {
          displayRow' = displayRow,
          actors' = actors.put(id, a.with("pc", "writeDisplay")),
        },
      } else all {
        pending' = NONE,
        hasCancel' = true,
        cancelled' = false,
        running' = running, generation' = generation, leaseOwner' = leaseOwner,
        keepStore,
        actors' = actors.put(id, a.with("pc", "work").with("work", pending)),
      },
      requests' = requests, nextId' = nextId,
    }
  }

  // The turn: `user_input`, `decide_then_resume`, or `compact`. Outside the
  // lock, so a submit or stop can cancel it at any point; that is modelled by
  // the outcome choice reading `cancelled`.
  def outcomesFor(work: str, isCancelled: bool): Set[str] =
    if (work == "compact") Set("complete", "failed")
    // Cancellation in the model stream returns Cancelled; during a tool it
    // settles to Paused.
    else if (isCancelled) Set("cancelled", "paused")
    else Set("complete", "paused", "failed", "cancelled")

  action actorWork(id: int, outcome: str): bool = {
    val a = actors.get(id)
    all {
      a.pc == "work",
      outcomesFor(a.work, cancelled).contains(outcome),
      // A decision on a transcript that is not paused fails to settle.
      val result = if (a.work == "decision" and not(paused)) "failed" else outcome
      // `user_input` rejects waiting calls and appends; a decision settles the
      // call and resumes; compact leaves the open call alone.
      val nowPaused = if (a.work == "compact") paused else result == "paused"
      all {
        paused' = nowPaused,
        pausedBy' = if (nowPaused) (if (a.work == "compact") pausedBy else "p1") else "none",
        lastDisplay' = displayOf(result),
        displayRow' = displayRow,
        keepSlot,
        actors' = actors.put(id, a.with("pc", "take").with("display", displayOf(result))),
        requests' = requests, nextId' = nextId,
      },
    }
  }

  // `sessions.set_turn_display(display)` after the lock is dropped.
  action actorWriteDisplay(id: int): bool = {
    val a = actors.get(id)
    all {
      a.pc == "writeDisplay",
      keepSlot,
      paused' = paused, pausedBy' = pausedBy, lastDisplay' = lastDisplay,
      displayRow' = a.display,
      actors' = actors.put(id, a.with("pc", "settleRead")),
      requests' = requests, nextId' = nextId,
    }
  }

  // `settle_lease`: read the transcript (an await).
  action actorSettleRead(id: int): bool = {
    val a = actors.get(id)
    all {
      a.pc == "settleRead",
      keepSlot, keepStore,
      actors' = if (paused) dropActor(id)
                else actors.put(id, a.with("pc", "settleLock").with("seenPaused", false)),
      requests' = requests, nextId' = nextId,
    }
  }

  // `settle_lease`: under the lock, release unless a new actor is running.
  action actorSettleLock(id: int): bool = {
    val a = actors.get(id)
    val stale = FIX_LEASE and generation != a.gen
    all {
      a.pc == "settleLock",
      running' = running, pending' = pending, hasCancel' = hasCancel,
      cancelled' = cancelled, generation' = generation,
      leaseOwner' = if (running or stale or leaseOwner != "p1") leaseOwner else "none",
      keepStore,
      actors' = dropActor(id),
      requests' = requests, nextId' = nextId,
    }
  }

  // ------------------------------------------------------------------
  // the other process

  action otherTakesLease = all {
    leaseOwner == "none",
    leaseOwner' = "p2",
    running' = running, pending' = pending, hasCancel' = hasCancel,
    cancelled' = cancelled, generation' = generation,
    keepStore, actors' = actors, requests' = requests, nextId' = nextId,
  }

  // A whole turn in the other process: it rejects or settles whatever was
  // open, then may pause on its own call. It does not touch our display row.
  action otherRunsTurn(endsPaused: bool): bool = all {
    leaseOwner == "p2",
    paused' = endsPaused,
    pausedBy' = if (endsPaused) "p2" else "none",
    displayRow' = displayRow, lastDisplay' = lastDisplay,
    keepSlot, actors' = actors, requests' = requests, nextId' = nextId,
  }

  action otherReleasesLease = all {
    leaseOwner == "p2",
    not(paused and pausedBy == "p2"),
    leaseOwner' = "none",
    running' = running, pending' = pending, hasCancel' = hasCancel,
    cancelled' = cancelled, generation' = generation,
    keepStore, actors' = actors, requests' = requests, nextId' = nextId,
  }

  // ------------------------------------------------------------------
  // step

  action step = any {
    userSubmits,
    userDecides,
    userCompacts,
    userStops,
    nondet id = oneOf(requests.keys().union(Set(-1)))
    all {
      requests.keys().contains(id),
      nondet ok = oneOf(Set(true, false))
      any {
        submitInterrupt(id),
        submitPrepare(id, ok),
        submitStartActor(id, ok),
        requestMaxIterations(id, ok),
        requestSpawn(id),
        requestNoteDisplay(id),
        decideOrCompactCheck(id, ok),
        decideOrCompactStart(id, ok),
        stopLock(id),
        stopWait(id),
      },
    },
    nondet id = oneOf(actors.keys().union(Set(-1)))
    all {
      actors.keys().contains(id),
      any {
        actorTake(id),
        nondet outcome = oneOf(Set("complete", "paused", "failed", "cancelled"))
        actorWork(id, outcome),
        actorWriteDisplay(id),
        actorSettleRead(id),
        actorSettleLock(id),
      },
    },
    otherTakesLease,
    nondet endsPaused = oneOf(Set(true, false))
    otherRunsTurn(endsPaused),
    otherReleasesLease,
  }


  // ------------------------------------------------------------------
  // witness helpers: fixed interleavings used by the tests below

  // A submit on an idle slot, through to the spawned actor and the Pending
  // write. The request gets id `req`; the actor gets `req + 1`.
  run submitSpawns(req: int): bool =
    userSubmits
      .then(submitInterrupt(req))
      .then(submitPrepare(req, true))
      .then(submitStartActor(req, true))
      .then(if (FIX_SPAWN) requestSpawn(req)
            else requestMaxIterations(req, true).then(requestSpawn(req)))

  run submitStarts(req: int): bool =
    submitSpawns(req).then(if (FIX_DISPLAY) all { unchangedAll } else requestNoteDisplay(req))

  // The actor runs one piece of work to `outcome` and clears `running`.
  run actorFinishes(actor: int, outcome: str): bool =
    actorTake(actor)
      .then(actorWork(actor, outcome))
      .then(actorTake(actor))

  // The display write that follows clearing `running`, when it is separate.
  run actorStoresDisplay(actor: int): bool =
    if (FIX_DISPLAY) all { unchangedAll } else actorWriteDisplay(actor)

  action unchangedAll = all {
    keepSlot, keepStore, actors' = actors, requests' = requests, nextId' = nextId,
  }

  // ------------------------------------------------------------------
  // properties

  def quiet: bool = actors.keys().size() == 0 and requests.keys().size() == 0

  // One `user_input` (or resume, or compact) at a time for the session.
  val oneTurnAtATime: bool = liveActors.size() <= 1

  // `running` means an actor exists or one is about to be spawned. When this
  // fails, every later submit is accepted into `pending` and never runs, and
  // `stop` waits forever.
  val runningHasActor: bool =
    running implies (
      liveActors.size() > 0
      or requests.keys().exists(r =>
        requests.get(r).pc == "spawn" or requests.get(r).pc == "maxIterations")
    )

  // A turn this process left paused keeps this process's lease, so another
  // process cannot resume a call this one still shows as pending.
  val pausedKeepsLease: bool = (paused and pausedBy == "p1") implies leaseOwner == "p1"

  // Once nothing is in flight, the stored display is the last outcome's. A
  // stuck `pending` is drawn as running in both front ends until a restart.
  val quietDisplayMatches: bool = quiet implies displayRow == lastDisplay

  // While a turn runs and no write is about to land, the row says `pending`.
  val runningDisplaysPending: bool =
    (running
      and requests.keys().size() == 0
      and actors.keys().forall(a => actors.get(a).pc != "writeDisplay"))
    implies displayRow == "pending"

  val allInvariants: bool = and {
    oneTurnAtATime,
    runningHasActor,
    pausedKeepsLease,
    quietDisplayMatches,
    runningDisplaysPending,
  }
}

// The code before the fixes. Each test is a witness: an interleaving that code
// allowed, ending in a state the named invariant rules out.
module unfixed {
  import chatRuntime(FIX_SPAWN = false, FIX_LEASE = false, FIX_DISPLAY = false).*

  // `max_iterations` fails after `running` is set: the slot is running with
  // no actor, and a later stop waits forever.
  run runningWithoutActorTest =
    init
      .then(userSubmits)
      .then(submitInterrupt(0))
      .then(submitPrepare(0, true))
      .then(submitStartActor(0, true))
      .then(requestMaxIterations(0, false))
      .expect(not(runningHasActor))
      .then(userStops)
      .then(stopLock(1))
      // The stop is waiting on a generation that never clears.
      .expect(running and requests.keys().contains(1))

  // A turn fails before the submit's `Pending` write lands. Everything goes
  // quiet with the row saying `pending`: both front ends draw it as running.
  run stuckPendingTest =
    init
      .then(submitSpawns(0))
      .then(actorFinishes(1, "failed"))
      .then(actorStoresDisplay(1))
      .then(actorSettleRead(1))
      .then(actorSettleLock(1))
      .then(requestNoteDisplay(0))
      .expect(not(quietDisplayMatches))
      .expect(displayRow == "pending" and not(running))

  // An idle write from the old actor lands after the new turn wrote `pending`.
  run idleWhileRunningTest =
    init
      .then(submitStarts(0))
      .then(actorFinishes(1, "complete"))
      .then(submitStarts(2))
      .then(actorStoresDisplay(1))
      .expect(not(runningDisplaysPending))
      .expect(running and displayRow == "idle")

  // `settle_lease` reads "not paused", a newer turn pauses, and then the old
  // read releases the lease. The paused turn has no owner.
  run pausedTurnLosesLeaseTest =
    init
      .then(submitStarts(0))
      .then(actorFinishes(1, "complete"))
      .then(actorStoresDisplay(1))
      .then(actorSettleRead(1))
      .then(submitStarts(2))
      .then(actorFinishes(3, "paused"))
      .then(actorStoresDisplay(3))
      .then(actorSettleRead(3))
      .then(actorSettleLock(1))
      .expect(not(pausedKeepsLease))
      // Another process can now take the session and resume our call.
      .then(otherTakesLease)
      .expect(leaseOwner == "p2" and pausedBy == "p1")
}

// The code as it is. The same interleavings, where the code still allows
// them, now keep the invariant.
//
// FIX_SPAWN: `start_*` read `max_iterations` before the slot lock.
// FIX_DISPLAY: each display write takes a ticket under the slot lock and an
// older ticket is dropped (`DisplayOrder`); this spec makes the write part of
// that step, which leaves the row the same.
// FIX_LEASE: `settle_lease` releases only for the generation that read.
module current {
  import chatRuntime(FIX_SPAWN = true, FIX_LEASE = true, FIX_DISPLAY = true).*

  run settingsErrorLeavesSlotIdleTest =
    init
      .then(userSubmits)
      .then(submitInterrupt(0))
      .then(submitPrepare(0, true))
      .then(submitStartActor(0, false))
      .expect(not(running) and runningHasActor and quiet)

  run failedTurnStoresFailedTest =
    init
      .then(submitSpawns(0))
      .then(actorFinishes(1, "failed"))
      .then(actorSettleRead(1))
      .then(actorSettleLock(1))
      .expect(quiet and displayRow == "failed" and quietDisplayMatches)

  run newTurnKeepsPendingTest =
    init
      .then(submitStarts(0))
      .then(actorFinishes(1, "complete"))
      .then(submitStarts(2))
      .expect(running and displayRow == "pending" and runningDisplaysPending)

  run pausedTurnKeepsLeaseTest =
    init
      .then(submitStarts(0))
      .then(actorFinishes(1, "complete"))
      .then(actorSettleRead(1))
      .then(submitStarts(2))
      .then(actorFinishes(3, "paused"))
      .then(actorSettleRead(3))
      .then(actorSettleLock(1))
      .expect(pausedKeepsLease and leaseOwner == "p1")
}
