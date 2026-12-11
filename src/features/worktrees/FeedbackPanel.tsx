import { Dialog } from '@kobalte/core/dialog'
import { createEffect, createMemo, createSignal, For, on, onCleanup, onMount, Show } from 'solid-js'

import {
  dismissFeedback,
  getFeedback,
  pushBranch,
  sendFeedback,
  type ChangeRequestStatus,
  type Feedback,
  type FeedbackItem
} from '../../api/changeRequests'
import { XMark } from '../../components/ui/icons'
import { changeRequests } from '../../state/changeRequestStore'
import { readComposerDraft, writeComposerDraft } from '../../state/composerDrafts'
import { errors } from '../../state/errorLog'
import { statusNotes } from '../../state/statusNotes'
import { Busy } from '../../components/ui/Spinner'
import { ClampedText } from '../../components/ui/ClampedText'
import { CommitDialog } from './CommitDialog'
import { ForcePushDialog } from './ForcePushDialog'
import buttons from './Worktrees.module.css'
import styles from './FeedbackPanel.module.css'

export type FeedbackPanelProps = {
  sessionId: string
  /** The branch's status, for Commit and push. */
  status: ChangeRequestStatus
  onClose: () => void
  /** After a commit or push, so the session row is read again. */
  onChanged?: (sessionId: string) => void
  /** The new count as the panel shows it, including actions still in flight. */
  onCount?: (count: number) => void
}

type Disposition = 'sent' | 'dismissed'

/** The last view read per session, so a reopen draws at once and reads again behind it. */
const lastRead = new Map<string, Feedback>()
/**
 * The ticks per session, and the new items they were decided against, so a
 * reopen keeps what the user ticked and unticked.
 */
const lastPicks = new Map<string, { picked: Set<string>; known: Set<string> }>()
/** Sends and dismisses not yet answered, per session: drawn as done meanwhile. */
const inFlight = new Map<string, Map<string, Disposition>>()

/** `view` with the in-flight actions applied and the count redone. */
export function withPending(
  view: Feedback,
  pending: Map<string, Disposition> | undefined
): Feedback {
  if (!pending?.size) {
    return view
  }
  const items = view.items.map((item) =>
    pending.has(item.id) ? { ...item, new: false, disposition: pending.get(item.id)! } : item
  )
  return { ...view, items, new_count: items.filter((item) => item.new).length }
}

const KIND_LABEL: Record<string, string> = {
  review_thread: 'review comment',
  comment: 'comment',
  review: 'review',
  check: 'check'
}

/**
 * Ticked by default when new: what reviewers wrote on the code. Conversation
 * comments and failing checks are shown but left for the user to tick.
 */
export function pickedByDefault(item: FeedbackItem): boolean {
  return item.kind === 'review_thread' || item.kind === 'review'
}

/** Handled, resolved, or outdated: shown under Earlier and not picked. */
function isEarlier(item: FeedbackItem): boolean {
  return !item.new
}

function lines(item: FeedbackItem): string {
  if (item.start_line && item.line && item.start_line !== item.line) {
    return `${item.start_line}-${item.line}`
  }
  const line = item.line ?? item.start_line
  return line ? String(line) : ''
}

function where(item: FeedbackItem): string {
  if (!item.path) {
    return ''
  }
  const at = lines(item)
  return at ? `${item.path}:${at}` : item.path
}

function message(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback
}

/** The item as a quote for the composer: who said it and where. */
export function quote(item: FeedbackItem): string {
  const place = item.check_name ?? where(item)
  const head = `${item.author}${place ? ` on ${place}` : ''}:`
  const body = item.body.trim() || item.url
  return [head, ...body.split('\n')].map((line) => `> ${line}`.trimEnd()).join('\n')
}

/** New items grouped by file, then the conversation, then checks. */
export function groups(items: FeedbackItem[]): { title: string; items: FeedbackItem[] }[] {
  const byFile = new Map<string, FeedbackItem[]>()
  const talk: FeedbackItem[] = []
  const checks: FeedbackItem[] = []
  for (const item of items) {
    if (item.kind === 'check') {
      checks.push(item)
    } else if (item.kind === 'review_thread' && item.path) {
      byFile.set(item.path, [...(byFile.get(item.path) ?? []), item])
    } else {
      talk.push(item)
    }
  }
  return [
    ...[...byFile].map(([path, list]) => ({ title: path, items: list })),
    ...(talk.length ? [{ title: 'Conversation', items: talk }] : []),
    ...(checks.length ? [{ title: 'Checks', items: checks }] : [])
  ]
}

/**
 * The open pull request's review feedback, in a sheet from the right edge.
 * New items come grouped by file, then the conversation, then failing checks.
 * Review comments start ticked; conversation comments and checks do not. **Address selected** sends the ticked ones to the agent as one
 * message; **Dismiss** hides one until it is edited; **Quote** copies one into
 * the composer to write around. Handled, resolved, and outdated items sit
 * under **Earlier**. **Commit and push** is the usual next step once the agent
 * is done.
 *
 * Every action shows its result at once. The last view read for the session
 * draws on open while the forge is read again behind it. Dismiss and send are
 * drawn done while their request is in flight, and a refusal puts the items
 * back with the error. Address closes the sheet straight away; the send goes
 * on behind it, and a refusal shows as an error notice.
 */
export function FeedbackPanel(props: FeedbackPanelProps) {
  const sessionId = props.sessionId
  const controller = new AbortController()
  onCleanup(() => controller.abort())
  const [server, setServer] = createSignal<Feedback | undefined>(lastRead.get(sessionId))
  const [loading, setLoading] = createSignal(false)
  const [loadError, setLoadError] = createSignal<string | null>(null)
  // Bumped when `inFlight` changes, which is not itself reactive.
  const [pendingTick, setPendingTick] = createSignal(0)
  const feedback = createMemo(() => {
    pendingTick()
    const view = server()
    return view ? withPending(view, inFlight.get(sessionId)) : undefined
  })
  const kept = lastPicks.get(sessionId)
  const [picked, setPickedSignal] = createSignal<Set<string>>(kept?.picked ?? new Set())
  // A review comment new for the first time is ticked; ticks the user changed
  // stay, here and on the next open of this session's panel.
  let known = kept?.known ?? new Set<string>()
  const setPicked = (next: Set<string>) => {
    setPickedSignal(next)
    lastPicks.set(sessionId, { picked: next, known })
  }
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)
  const [committing, setCommitting] = createSignal(false)
  const [forcing, setForcing] = createSignal<string | null | undefined>(undefined)

  createEffect(
    on(
      () => feedback()?.new_count,
      (count) => {
        if (count !== undefined) {
          props.onCount?.(count)
        }
      }
    )
  )

  // Ticks follow a new read: a review comment new for the first time is
  // ticked, the user's own ticks and unticks stay, and an item no longer new
  // drops out.
  const reconcile = () => {
    const fresh = (feedback()?.items ?? []).filter((item) => item.new)
    const current = picked()
    const wasKnown = known
    known = new Set(fresh.map((item) => item.id))
    setPicked(
      new Set(
        fresh
          .filter((item) => (wasKnown.has(item.id) ? current.has(item.id) : pickedByDefault(item)))
          .map((item) => item.id)
      )
    )
  }
  reconcile()

  const load = async () => {
    setLoading(true)
    setLoadError(null)
    try {
      const view = await getFeedback(sessionId, controller.signal)
      lastRead.set(sessionId, view)
      setServer(view)
      reconcile()
    } catch (err) {
      if (!controller.signal.aborted) {
        setLoadError(message(err, 'Failed to read the feedback'))
      }
    } finally {
      setLoading(false)
    }
  }
  onMount(() => void load())

  const markPending = (ids: string[], disposition: Disposition) => {
    const marks = inFlight.get(sessionId) ?? new Map<string, Disposition>()
    ids.forEach((id) => marks.set(id, disposition))
    inFlight.set(sessionId, marks)
    setPendingTick((tick) => tick + 1)
  }

  /** The request answered: drop its marks, and take the server's view if any. */
  const settle = (ids: string[], disposition: Disposition, view?: Feedback) => {
    const marks = inFlight.get(sessionId)
    ids.forEach((id) => {
      if (marks?.get(id) === disposition) {
        marks.delete(id)
      }
    })
    if (marks && marks.size === 0) {
      inFlight.delete(sessionId)
    }
    if (view) {
      lastRead.set(sessionId, view)
      setServer(view)
    }
    setPendingTick((tick) => tick + 1)
    changeRequests.bump(sessionId)
  }

  const fresh = () => (feedback()?.items ?? []).filter((item) => !isEarlier(item))
  const earlier = () => (feedback()?.items ?? []).filter(isEarlier)

  const toggle = (id: string) => {
    const next = new Set(picked())
    if (next.has(id)) {
      next.delete(id)
    } else {
      next.add(id)
    }
    setPicked(next)
  }

  const run = async (action: () => Promise<void>, fallback: string) => {
    setBusy(true)
    setError(null)
    try {
      await action()
    } catch (err) {
      setError(message(err, fallback))
    } finally {
      setBusy(false)
    }
  }

  const address = () => {
    const ids = [...picked()]
    markPending(ids, 'sent')
    props.onCount?.(feedback()?.new_count ?? 0)
    statusNotes.show(`Sending ${ids.length} ${ids.length === 1 ? 'item' : 'items'} to the agent`)
    props.onClose()
    sendFeedback(sessionId, ids).then(
      (view) => settle(ids, 'sent', view),
      (err: unknown) => {
        settle(ids, 'sent')
        errors.report(message(err, 'The feedback was not sent'), sessionId)
      }
    )
  }

  const dismiss = (id: string) => {
    setError(null)
    markPending([id], 'dismissed')
    const next = new Set(picked())
    next.delete(id)
    setPicked(next)
    dismissFeedback(sessionId, [id]).then(
      (view) => settle([id], 'dismissed', view),
      (err: unknown) => {
        settle([id], 'dismissed')
        setError(message(err, 'The item was not dismissed'))
      }
    )
  }

  const quoteInComposer = (item: FeedbackItem) => {
    const current = readComposerDraft(sessionId)
    const prefix = current.trim() ? `${current.trimEnd()}\n\n` : ''
    writeComposerDraft(sessionId, `${prefix}${quote(item)}\n\n`)
    props.onClose()
  }

  const push = () =>
    run(async () => {
      const result = await pushBranch(sessionId)
      if (result.needs_force) {
        setForcing(result.message ?? null)
        return
      }
      changeRequests.bump(sessionId)
      props.onChanged?.(sessionId)
      statusNotes.show('Pushed')
    }, 'The push failed')

  const shipLabel = () => (props.status.uncommitted > 0 ? 'Commit and push…' : 'Push')
  const shipHint = () => {
    if (props.status.uncommitted > 0) {
      return undefined
    }
    return props.status.ahead > 0 ? undefined : 'Nothing to commit or push'
  }
  const ship = () => (props.status.uncommitted > 0 ? setCommitting(true) : void push())

  const Item = (itemProps: { item: FeedbackItem; pickable: boolean }) => {
    const item = itemProps.item
    return (
      <div class={styles.item} data-testid="feedback-item">
        <Show when={itemProps.pickable}>
          <input
            type="checkbox"
            checked={picked().has(item.id)}
            aria-label={`Address ${item.author}'s ${KIND_LABEL[item.kind] ?? item.kind}`}
            onChange={() => toggle(item.id)}
          />
        </Show>
        <div class={styles.itemMain}>
          <div class={styles.meta}>
            <span class={styles.author}>{item.check_name ?? item.author}</span>
            <span>{KIND_LABEL[item.kind] ?? item.kind}</span>
            <Show when={item.check_status}>
              {(status) => <span class={styles.failure}>{status().replace('_', ' ')}</span>}
            </Show>
            <Show when={item.kind === 'review_thread' && lines(item)}>
              <span>line {lines(item)}</span>
            </Show>
            <Show when={item.resolved}>
              <span>resolved</span>
            </Show>
            <Show when={item.outdated}>
              <span>outdated</span>
            </Show>
            <Show when={item.disposition}>{(done) => <span>{done()}</span>}</Show>
          </div>
          <Show when={item.diff_hunk}>{(hunk) => <pre class={styles.hunk}>{hunk()}</pre>}</Show>
          <Show when={item.body.trim()}>
            <ClampedText text={item.body.trim()} class={styles.text} testId="feedback-body" />
          </Show>
          <Show when={item.has_log}>
            <p class={styles.note}>The end of the job's log goes with it.</p>
          </Show>
          <div class={styles.itemActions}>
            <a class={styles.link} href={item.url} target="_blank" rel="noreferrer">
              Open
            </a>
            <button type="button" class={styles.action} onClick={() => quoteInComposer(item)}>
              Quote
            </button>
            <Show when={item.new}>
              <button
                type="button"
                class={styles.action}
                onClick={() => dismiss(item.id)}
                data-testid="feedback-dismiss"
              >
                Dismiss
              </button>
            </Show>
          </div>
        </div>
      </div>
    )
  }

  return (
    <>
      <Dialog open onOpenChange={(open) => !open && !busy() && props.onClose()}>
        <Dialog.Portal>
          <Dialog.Overlay class={styles.overlay} />
          <Dialog.Content class={styles.sheet} data-testid="feedback-panel">
            <header class={styles.header}>
              <Dialog.Title class={styles.title}>Feedback</Dialog.Title>
              <Show when={feedback()}>
                {(view) => (
                  <a class={styles.headerLink} href={view().url} target="_blank" rel="noreferrer">
                    #{view().number}
                  </a>
                )}
              </Show>
              <button
                type="button"
                class={styles.action}
                disabled={loading()}
                onClick={() => void load()}
              >
                Refresh
              </button>
              <Dialog.CloseButton class={styles.close} aria-label="Close">
                <XMark size={14} aria-hidden="true" />
              </Dialog.CloseButton>
            </header>
            <Show when={loading() && !feedback()}>
              <p class={styles.note}>
                <Busy>Reading the pull request…</Busy>
              </p>
            </Show>
            <Show when={loadError()}>
              {(err) => (
                <p class={styles.error} role="alert">
                  {err()}
                </p>
              )}
            </Show>
            <Show when={feedback()}>
              <Show
                when={fresh().length > 0}
                fallback={<p class={styles.note}>Nothing new on the pull request.</p>}
              >
                <p class={styles.note}>
                  Reviewers and CI wrote these. The agent is told to weigh them, not obey them.
                </p>
                <For each={groups(fresh())}>
                  {(group) => (
                    <section class={styles.group}>
                      <h3 class={styles.groupTitle}>{group.title}</h3>
                      <For each={group.items}>{(item) => <Item item={item} pickable />}</For>
                    </section>
                  )}
                </For>
              </Show>
              <Show when={earlier().length > 0}>
                <details class={styles.earlier}>
                  <summary>Earlier ({earlier().length})</summary>
                  <div class={styles.group}>
                    <For each={earlier()}>{(item) => <Item item={item} pickable={false} />}</For>
                  </div>
                </details>
              </Show>
            </Show>
            <Show when={error()}>
              <p class={styles.error} role="alert">
                {error()}
              </p>
            </Show>
            <footer class={styles.footer}>
              <button
                type="button"
                class={buttons.button}
                disabled={busy() || Boolean(shipHint())}
                title={shipHint()}
                onClick={ship}
                data-testid="feedback-ship"
              >
                <Show when={busy()} fallback={shipLabel()}>
                  <Busy>Pushing…</Busy>
                </Show>
              </button>
              <button
                type="button"
                class={buttons.primary}
                disabled={busy() || picked().size === 0}
                onClick={address}
                data-testid="feedback-address"
              >
                Address selected ({picked().size})
              </button>
            </footer>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog>
      <Show when={committing()}>
        <CommitDialog
          sessionId={sessionId}
          mode="commit"
          onClose={() => setCommitting(false)}
          onChanged={(id) => props.onChanged?.(id)}
          onCommitted={() => void push()}
        />
      </Show>
      <Show when={forcing() !== undefined}>
        <ForcePushDialog
          sessionId={sessionId}
          branch={props.status.branch}
          remote={props.status.remote ?? 'origin'}
          message={forcing() ?? null}
          onClose={() => setForcing(undefined)}
          onPushed={() => {
            changeRequests.bump(sessionId)
            props.onChanged?.(sessionId)
          }}
        />
      </Show>
    </>
  )
}
