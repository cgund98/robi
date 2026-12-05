// -*- mode: Bluespec; -*-
//
// The web shell's view of one chat session, and the server it follows.
//
// Client: src/state/chatStore.ts and src/features/chat/useAgentEvents.ts.
// Server: the runtime in chat_runtime.qnt, taken here as atomic (that spec's
// `fixed` module), plus the frames it publishes on the event bus.
//
// The client learns the server's state from three places: HTTP replies, SSE
// frames, and reads (refetches). Each can arrive late. The store resolves the
// races with revision stamps: a read that started before a local write keeps
// the local value. This spec checks that once everything has been delivered
// the screen agrees with the server, and that a failure or an approval the
// user must act on is on screen.
//
// One session, and it is the one on screen. See
// docs/src/reference/state-specs.md.
module chatClient {
  // ---- types ----

  type Frame = {
    // turn_started | delta | message_updated | turn_finished | session_updated
    kind: str,
    // The outcome for turn_finished, the display for session_updated.
    value: str,
  }

  type Server = {
    // `running_session_ids` contains the session: `has_pending_agent`.
    running: bool,
    // A `user_input` (or resume) is in progress.
    inTurn: bool,
    // `pending` holds work the actor has not taken.
    work: bool,
    // `turn_display` as stored.
    display: str,
    // The display the actor will store when it goes idle.
    final: str,
    // The transcript has a tool call waiting on approval.
    paused: bool,
    // The last finished turn failed and no instruction was sent since.
    lastFailed: bool,
  }

  type Client = {
    // phaseBySession: idle | thinking (thinking and responding are one here)
    phase: str,
    // The session row's copies.
    hasPending: bool,
    turnDisplay: str,
    // The transcript copy shows the approval card.
    paused: bool,
    // turnErrorBySession: the failed-turn banner under the transcript.
    turnError: bool,
    busy: bool,
    stopping: bool,
    stopTick: int,
    // localRevision and the stamps keyed on it.
    rev: int,
    pendingRev: int,
    displayRev: int,
    msgRev: int,
    // startFetch generation for the session key.
    sessGen: int,
    // requestMessage: a fetch is in flight and another frame arrived.
    msgDirty: bool,
  }

  type Read = {
    // transcript reads: finish | stop | catchup | hydrate
    // session read: refresh
    // message read: message
    kind: str,
    seenAt: int,
    tick: int,
    gen: int,
    // Transcript reads in flight are shared (`readTranscript`): a read joins
    // the flight that is already out and gets its result.
    flight: int,
    served: bool,
    running: bool,
    display: str,
    paused: bool,
  }

  type Http = {
    // none | sent | ok
    submit: str,
    stop: str,
    // none | sent | ok | refused
    decide: str,
  }

  var srv: Server
  var cli: Client
  var http: Http
  var queue: List[Frame]
  var connected: bool
  var reads: int -> Read
  var nextRead: int

  // ---- helpers ----

  pure def displayOf(outcome: str): str =
    if (outcome == "paused") "awaiting_approval"
    else if (outcome == "failed") "failed"
    else "idle"

  def publish(frames: List[Frame]): List[Frame] =
    if (connected) queue.concat(frames) else queue

  pure def frame(kind: str, value: str): Frame = { kind: kind, value: value }

  pure val TRANSCRIPT_KINDS = Set("finish", "stop", "catchup", "hydrate")

  // Start a transcript read, or join the one already out.
  def transcriptRead(c: Client, kind: str): (Client, Read) = {
    val open = reads.keys().filter(r =>
      TRANSCRIPT_KINDS.contains(reads.get(r).kind) and not(reads.get(r).served))
    if (open.size() > 0) {
      val f = reads.get(open.fold(-1, (acc, r) => if (r > acc) r else acc))
      (c, f.with("kind", kind).with("tick", c.stopTick))
    } else {
      val g = c.sessGen + 1
      (c.with("sessGen", g),
       { kind: kind, seenAt: c.rev, tick: c.stopTick, gen: g, flight: nextRead,
         served: false, running: false, display: "idle", paused: false })
    }
  }

  def sessionRead(c: Client): (Client, Read) = {
    val g = c.sessGen + 1
    (c.with("sessGen", g),
     { kind: "refresh", seenAt: c.rev, tick: c.stopTick, gen: g, flight: nextRead,
       served: false, running: false, display: "idle", paused: false })
  }

  pure def messageRead(c: Client, id: int): Read =
    { kind: "message", seenAt: c.rev, tick: c.stopTick, gen: 0, flight: id,
      served: false, running: false, display: "idle", paused: false }

  pure def bump(c: Client): Client = c.with("rev", c.rev + 1)
  // stampPending
  pure def stampPending(c: Client): Client =
    c.with("rev", c.rev + 1).with("pendingRev", c.rev + 1)

  // `replaceSession`: a fetched row, kept fields a newer local write set.
  pure def mergeSession(c: Client, r: Read): Client =
    if (r.gen != c.sessGen) c
    else {
      val hp0 = if (c.pendingRev > r.seenAt) c.hasPending else r.running
      if (c.displayRev > r.seenAt)
        c.with("hasPending", if (c.turnDisplay == "awaiting_approval") false else hp0)
      else c.with("hasPending", hp0).with("turnDisplay", r.display)
    }

  // `mergeMessages`: a message stamped after the read started is kept.
  pure def mergeMessages(c: Client, r: Read): Client =
    if (c.msgRev > r.seenAt) c else c.with("paused", r.paused)

  // `nextPhase`, from the fetched row's `has_pending_agent`.
  pure def nextPhase(c: Client, r: Read): str =
    if (c.pendingRev > r.seenAt and c.phase == "thinking") c.phase
    else if (not(r.running)) "idle"
    else "thinking"

  def removeRead(id: int): int -> Read =
    reads.keys().exclude(Set(id)).mapBy(k => reads.get(k))

  // ---- init ----

  action init = all {
    srv' = { running: false, inTurn: false, work: false, display: "idle",
             final: "idle", paused: false, lastFailed: false },
    cli' = { phase: "idle", hasPending: false, turnDisplay: "idle", paused: false,
             turnError: false, busy: false, stopping: false, stopTick: 0, rev: 0,
             pendingRev: 0, displayRev: 0, msgRev: 0, sessGen: 0, msgDirty: false },
    http' = { submit: "none", stop: "none", decide: "none" },
    queue' = [],
    connected' = true,
    reads' = Map(),
    nextRead' = 0,
  }

  // ==================================================================
  // client actions the user takes

  // `sendInstruction` on the active session.
  action userSends = all {
    not(cli.busy), http.submit == "none",
    cli' = cli.with("busy", true).with("turnError", false).with("stopTick", cli.stopTick + 1),
    http' = http.with("submit", "sent"),
    srv' = srv, queue' = queue, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // `stopAgent`: only while the phase is busy.
  action userStops = all {
    cli.phase != "idle", not(cli.stopping), http.stop == "none",
    cli' = cli.with("stopping", true),
    http' = http.with("stop", "sent"),
    srv' = srv, queue' = queue, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // `decideCall` from the approval card.
  action userDecides = all {
    cli.paused, not(cli.busy), http.decide == "none",
    val c = stampPending(cli)
    cli' = c.with("busy", true).with("phase", "thinking").with("hasPending", true),
    http' = http.with("decide", "sent"),
    srv' = srv, queue' = queue, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // ==================================================================
  // server

  // `submit`: accepted while idle (starts an actor) or running (interrupt).
  action serverAcceptsSubmit = all {
    http.submit == "sent",
    srv' = srv.with("running", true).with("work", true).with("display", "pending")
              .with("lastFailed", false),
    queue' = publish([frame("session_updated", "pending")]),
    http' = http.with("submit", "ok"),
    cli' = cli, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // `decide`: refused while running, accepted on a paused transcript.
  action serverAcceptsDecide = all {
    http.decide == "sent",
    if (srv.running or not(srv.paused)) all {
      srv' = srv, queue' = queue,
      http' = http.with("decide", "refused"),
    } else all {
      srv' = srv.with("running", true).with("work", true).with("display", "pending"),
      queue' = publish([frame("session_updated", "pending")]),
      http' = http.with("decide", "ok"),
    },
    cli' = cli, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // The actor takes the work and the loop starts a turn. An open call is
  // rejected (or, for a decision, settled) first.
  action serverTurnStarts = all {
    srv.running, srv.work, not(srv.inTurn),
    srv' = srv.with("inTurn", true).with("work", false).with("paused", false),
    queue' = publish(
      if (srv.paused) [frame("message_updated", ""), frame("turn_started", "")]
      else [frame("turn_started", "")]),
    cli' = cli, http' = http, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  action serverStreams = all {
    srv.inTurn,
    queue' = publish([frame("delta", "text")]),
    srv' = srv, cli' = cli, http' = http, connected' = connected, reads' = reads,
    nextRead' = nextRead,
  }

  // The turn ends. A turn with newer work queued was cancelled by the submit.
  action serverTurnEnds(outcome: str): bool = all {
    srv.inTurn,
    Set("complete", "paused", "failed", "cancelled").contains(outcome),
    val result = if (srv.work) "cancelled" else outcome
    all {
      srv' = srv.with("inTurn", false).with("final", displayOf(result))
                .with("paused", result == "paused"),
      queue' = publish(
        if (result == "paused") [frame("message_updated", ""), frame("turn_finished", result)]
        else [frame("turn_finished", result)]),
    },
    cli' = cli, http' = http, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // The actor finds no work, clears running, then stores and publishes the
  // display (`run_actor`'s idle tail).
  action serverActorIdles = all {
    srv.running, not(srv.inTurn), not(srv.work),
    srv' = srv.with("running", false).with("display", srv.final)
              .with("lastFailed", srv.final == "failed"),
    queue' = publish([frame("session_updated", srv.final)]),
    cli' = cli, http' = http, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // `stop`: cancel, drop pending, wait for the actor to go idle, reply.
  action serverStops = all {
    http.stop == "sent",
    if (srv.running) {
      val final = if (srv.inTurn) "idle" else srv.final
      all {
        srv' = srv.with("running", false).with("inTurn", false).with("work", false)
                  // `run_actor` stores the display of the last turn it ran,
                  // even when a newer instruction was dropped by this stop.
                  // That instruction already answered any failure.
                  .with("final", final).with("display", final),
        queue' = publish(
          if (srv.inTurn) [frame("turn_finished", "cancelled"), frame("session_updated", final)]
          else [frame("session_updated", final)]),
      }
    } else all { srv' = srv, queue' = queue },
    http' = http.with("stop", "ok"),
    cli' = cli, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // A read is answered with the server's state now. Every read sharing the
  // flight gets the same answer.
  action serverAnswersRead(id: int): bool = {
    val r = reads.get(id)
    all {
      not(r.served),
      reads' = reads.keys().mapBy(k => {
        val x = reads.get(k)
        // Flight ids are unique per read, so only joined transcript reads
        // share one.
        if (k == id or (x.flight == r.flight and not(x.served)))
          x.with("served", true).with("running", srv.running)
           .with("display", srv.display).with("paused", srv.paused)
        else x
      }),
      srv' = srv, cli' = cli, http' = http, queue' = queue, connected' = connected,
      nextRead' = nextRead,
    }
  }

  // ==================================================================
  // network

  // The stream drops. Frames not yet delivered are lost, and nothing is
  // queued until it reconnects.
  action streamDrops = all {
    connected,
    connected' = false,
    queue' = [],
    srv' = srv, cli' = cli, http' = http, reads' = reads, nextRead' = nextRead,
  }

  // `onopen`: `hydrateFromStream` reads the session list and the transcript.
  action streamReconnects = all {
    not(connected),
    connected' = true,
    queue' = queue,
    val p = transcriptRead(cli, "hydrate")
    all {
      cli' = p._1,
      reads' = reads.put(nextRead, p._2),
      nextRead' = nextRead + 1,
    },
    srv' = srv, http' = http,
  }

  // ==================================================================
  // client: HTTP replies

  action submitReturns = all {
    http.submit == "ok",
    val c = stampPending(cli)
    cli' = c.with("busy", false).with("phase", "thinking").with("hasPending", true),
    http' = http.with("submit", "none"),
    srv' = srv, queue' = queue, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // `stopAgent` after the call: idle, then a transcript read.
  action stopReturns = all {
    http.stop == "ok",
    val c0 = cli.with("stopTick", cli.stopTick + 1).with("stopping", false)
                .with("phase", "idle")
    val p = transcriptRead(c0, "stop")
    all {
      cli' = p._1,
      reads' = reads.put(nextRead, p._2),
      nextRead' = nextRead + 1,
    },
    http' = http.with("stop", "none"),
    srv' = srv, queue' = queue, connected' = connected,
  }

  // `decideCall`: busy off on success. A refusal refetches the call and, if
  // it still looks open, puts the session back to idle.
  action decideReturns = all {
    http.decide == "ok" or http.decide == "refused",
    if (http.decide == "ok") cli' = cli.with("busy", false)
    else {
      val stillOpen = srv.paused
      val c = if (stillOpen) stampPending(cli) else cli
      cli' = c.with("busy", false)
              .with("phase", if (stillOpen) "idle" else c.phase)
              .with("hasPending", if (stillOpen) false else c.hasPending)
              .with("paused", srv.paused)
    },
    http' = http.with("decide", "none"),
    srv' = srv, queue' = queue, connected' = connected, reads' = reads, nextRead' = nextRead,
  }

  // ==================================================================
  // client: frames

  action deliverFrame = all {
    connected, queue.length() > 0,
    val f = queue.head()
    if (f.kind == "turn_started" or f.kind == "delta") all {
      // setPhase / noteDelta
      cli' = stampPending(cli).with("phase", "thinking"),
      reads' = reads, nextRead' = nextRead,
    } else if (f.kind == "message_updated") {
      // requestMessage: one fetch per message, a second frame marks it dirty.
      val inFlight = reads.keys().exists(r => reads.get(r).kind == "message")
      if (inFlight) all {
        cli' = cli.with("msgDirty", true), reads' = reads, nextRead' = nextRead,
      } else all {
        cli' = cli,
        reads' = reads.put(nextRead, messageRead(cli, nextRead)),
        nextRead' = nextRead + 1,
      }
    } else if (f.kind == "turn_finished") {
      // finishTurn: banner on failure, phase idle unless stopping, refetch.
      val c0 = cli.with("turnError", cli.turnError or f.value == "failed")
                  .with("phase", if (cli.stopping) cli.phase else "idle")
      val p = transcriptRead(c0, "finish")
      all {
        cli' = p._1,
        reads' = reads.put(nextRead, p._2),
        nextRead' = nextRead + 1,
      }
    } else {
      // session_updated: noteTurnDisplay, then refreshSession.
      val c0 = bump(cli)
      val c1 = c0.with("displayRev", c0.rev).with("turnDisplay", f.value)
                 .with("hasPending", if (f.value == "awaiting_approval") false else cli.hasPending)
      val p = sessionRead(c1)
      all {
        cli' = p._1,
        reads' = reads.put(nextRead, p._2),
        nextRead' = nextRead + 1,
      }
    },
    queue' = queue.tail(),
    srv' = srv, http' = http, connected' = connected,
  }

  // The 2 s watchdog: a busy phase with nothing heard reloads the transcript.
  action watchdogFires = all {
    cli.phase == "thinking", not(cli.stopping), queue.length() == 0,
    not(reads.keys().exists(r => reads.get(r).kind == "catchup")),
    val p = transcriptRead(cli, "catchup")
    all {
      cli' = p._1,
      reads' = reads.put(nextRead, p._2),
      nextRead' = nextRead + 1,
    },
    srv' = srv, http' = http, queue' = queue, connected' = connected,
  }

  // ==================================================================
  // client: a read comes back

  action applyRead(id: int): bool = {
    val r = reads.get(id)
    all {
      r.served,
      if (r.kind == "refresh") all {
        cli' = mergeSession(cli, r),
        reads' = removeRead(id), nextRead' = nextRead,
      } else if (r.kind == "message") all {
        // upsertMessage stamps the row; a dirty fetch goes out again.
        val c = bump(cli)
        val c1 = c.with("msgRev", c.rev).with("paused", r.paused).with("msgDirty", false)
        all {
          cli' = c1,
          reads' = if (cli.msgDirty) removeRead(id).put(nextRead, messageRead(c1, nextRead))
                   else removeRead(id),
          nextRead' = if (cli.msgDirty) nextRead + 1 else nextRead,
        },
      } else if (r.kind == "finish" or r.kind == "stop") all {
        // applyTranscript(..., 'preserve'), dropped after a newer send or stop.
        cli' = if (r.tick != cli.stopTick) cli else mergeMessages(mergeSession(cli, r), r),
        reads' = removeRead(id), nextRead' = nextRead,
      } else if (r.kind == "catchup") all {
        // catchUpTranscript: only while still busy and not stopping.
        cli' = if (cli.phase != "thinking" or cli.stopping) cli
               else {
                 val c = mergeMessages(mergeSession(cli, r), r)
                 if (r.gen == cli.sessGen) c.with("phase", nextPhase(cli, r)) else c
               },
        reads' = removeRead(id), nextRead' = nextRead,
      } else all {
        // hydrate: applyTranscript(..., 'session').
        cli' = {
          val c = mergeMessages(mergeSession(cli, r), r)
          if (r.gen == cli.sessGen) c.with("phase", nextPhase(cli, r)) else c
        },
        reads' = removeRead(id), nextRead' = nextRead,
      },
      srv' = srv, http' = http, queue' = queue, connected' = connected,
    }
  }

  // ==================================================================

  action step = any { stepConnected, streamDrops, streamReconnects }

  // Every step except the stream dropping. With this relation each frame is
  // delivered exactly once, in order.
  action stepConnected = any {
    userSends,
    userStops,
    userDecides,
    serverAcceptsSubmit,
    serverAcceptsDecide,
    serverTurnStarts,
    serverStreams,
    nondet outcome = oneOf(Set("complete", "paused", "failed", "cancelled"))
    serverTurnEnds(outcome),
    serverActorIdles,
    serverStops,
    submitReturns,
    stopReturns,
    decideReturns,
    deliverFrame,
    watchdogFires,
    nondet id = oneOf(reads.keys().union(Set(-1)))
    all {
      reads.keys().contains(id),
      any { serverAnswersRead(id), applyRead(id) },
    },
  }

  // ==================================================================
  // properties

  // Everything sent has been answered and delivered, and the server is idle.
  def settled: bool = and {
    connected,
    queue.length() == 0,
    reads.keys().size() == 0,
    http.submit == "none", http.stop == "none", http.decide == "none",
    not(srv.running),
  }

  // The sidebar mark (`sessionMark` in recents.ts).
  def markOf(c: Client): str =
    if (c.turnDisplay == "awaiting_approval") "awaiting"
    else if (c.hasPending or c.turnDisplay == "pending" or c.phase != "idle") "running"
    else "idle"

  def serverMark: str =
    if (srv.display == "awaiting_approval") "awaiting"
    else if (srv.running) "running"
    else "idle"

  // Once settled with the phase idle, the row and transcript copies agree.
  val settledAgrees: bool =
    (settled and cli.phase == "idle") implies and {
      not(cli.hasPending),
      cli.turnDisplay == srv.display,
      cli.paused == srv.paused,
    }

  // Once settled, nothing looks busy. The watchdog repairs a violation about
  // two seconds later, so a violation is a visible lag, not a stuck screen.
  val settledIdle: bool = settled implies cli.phase == "idle"

  // A failed turn the user has not answered shows its banner.
  val failureShown: bool = (settled and srv.lastFailed) implies cli.turnError

  // A call waiting on approval shows its card and the sidebar's awaiting
  // mark. The phase is left to `settledIdle`.
  val approvalShown: bool =
    (settled and srv.paused) implies and {
      cli.paused, markOf(cli) == "awaiting",
    }

  // While a turn runs and every frame is delivered, the session looks busy.
  val runningShown: bool =
    (connected and queue.length() == 0 and reads.keys().size() == 0
      and http.submit == "none" and http.stop == "none" and http.decide == "none"
      and srv.running)
    implies markOf(cli) == "running"

  val allInvariants: bool = and {
    settledAgrees, failureShown, approvalShown, runningShown,
  }

  // ==================================================================
  // witnesses

  run serveAndApply(id: int): bool = serverAnswersRead(id).then(applyRead(id))

  // The stream drops while a turn fails. The reconnect reads the session and
  // the transcript, but the banner only comes from the `turn_finished` frame,
  // and the row's `failed` display is not drawn. The failure is not shown.
  run failureLostOnDropTest =
    init
      .then(userSends)
      .then(serverAcceptsSubmit)
      .then(deliverFrame)               // session_updated(pending): read 0
      .then(submitReturns)
      .then(serverTurnStarts)
      .then(streamDrops)
      .then(serverTurnEnds("failed"))
      .then(serverActorIdles)
      .then(streamReconnects)           // hydrate: read 1
      .then(serveAndApply(0))
      .then(serveAndApply(1))
      .expect(settled and srv.lastFailed and srv.display == "failed")
      .expect(not(cli.turnError) and not(failureShown))
      .expect(cli.phase == "idle" and settledAgrees)

  // The 202 for a send arrives after the turn it started has finished and the
  // user has pressed stop. The stop's transcript read joins the finish read
  // already out, which started before the 202 stamped `has_pending_agent`, so
  // every read is judged older than that stamp. The phase is idle, so the
  // watchdog never runs, and the sidebar shows the chat as running until
  // something else refetches it.
  run lateReplyLeavesRunningMarkTest =
    init
      .then(userSends)
      .then(serverAcceptsSubmit)
      .then(serverTurnStarts)
      .then(serverTurnEnds("complete"))
      .then(deliverFrame)               // session_updated(pending): read 0
      .then(deliverFrame)               // turn_started: thinking
      .then(userStops)
      .then(serverActorIdles)
      .then(deliverFrame)               // turn_finished: finish read 1
      .then(deliverFrame)               // session_updated(idle): read 2
      .then(serverStops)
      .then(submitReturns)
      .then(stopReturns)                // joins flight 1 as read 3
      .expect(reads.get(3).flight == 1 and reads.get(3).seenAt < cli.pendingRev)
      .then(serveAndApply(0))
      .then(serverAnswersRead(1))
      .then(applyRead(1))
      .then(applyRead(3))
      .then(serveAndApply(2))
      .expect(settled and cli.phase == "idle")
      .expect(cli.hasPending and markOf(cli) == "running" and not(settledAgrees))

  // The same late 202 without a stop leaves the phase on thinking after the
  // server is idle. That breaks `settledIdle`, and the watchdog repairs it.
  run watchdogRepairsLateReplyTest =
    init
      .then(userSends)
      .then(serverAcceptsSubmit)
      .then(serverTurnStarts)
      .then(serverTurnEnds("complete"))
      .then(serverActorIdles)
      .then(deliverFrame)               // session_updated(pending): read 0
      .then(deliverFrame)               // turn_started
      .then(deliverFrame)               // turn_finished: read 1
      .then(deliverFrame)               // session_updated(idle): read 2
      .then(serveAndApply(0))
      .then(serveAndApply(1))
      .then(serveAndApply(2))
      .then(submitReturns)
      .expect(settled and cli.phase == "thinking" and not(settledIdle))
      .then(watchdogFires)              // catchup: read 3
      .then(serveAndApply(3))
      .expect(settled and cli.phase == "idle" and settledAgrees and settledIdle)
}
