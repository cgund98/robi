import { Dialog } from '@kobalte/core/dialog'
import { createEffect, createSignal, For, Show } from 'solid-js'

import type { Worktree } from '../../api/sessions'
import type { MergeSide, MergeStatus } from '../../api/worktrees'
import { Busy } from '../../components/ui/Spinner'
import { Check, XMark } from '../../components/ui/icons'
import { openPath, reporting } from '../editor/open'
import { openLabel } from '../../state/editorStore'
import styles from './ConflictPanel.module.css'
import { plural } from './worktreeText'

/** The action in flight: a file's side, every file's side, or a step of the flow. */
export type ConflictAction =
  | { kind: 'side'; path: string; side: MergeSide }
  | { kind: 'all'; side: MergeSide }
  | { kind: 'continue' }
  | { kind: 'abort' }
  | { kind: 'ask' }

export type ConflictPanelProps = {
  sessionId: string
  worktree: Worktree
  /** The branch being merged into, or the base being synced with. */
  target: string
  /** A sync with the base, rather than a merge into a branch. */
  sync: boolean
  merge: MergeStatus
  pending: ConflictAction | null
  error: string | null
  /** The agent was asked to resolve; continue once its turn ends. */
  asked: boolean
  onSide: (path: string, side: MergeSide) => void
  onAllSides: (side: MergeSide) => void
  onContinue: () => void
  onAbort: () => void
  onAsk: () => void
  onClose: () => void
}

/**
 * A merge or sync that stopped on a conflict, in a sheet from the right edge.
 * It lists the conflicting files with a side to keep for each (or for all),
 * opens a file in the editor, and counts the files resolved at this step. A
 * rebase that stops again on a later commit starts a new count. Continue,
 * Abort, and Ask the agent to resolve run from its footer. The card above the
 * composer, the branch chip's **Solve conflict**, and a merge or sync that
 * just stopped open it. Mounted while it is open; the card owns the status.
 */
export function ConflictPanel(props: ConflictPanelProps) {
  const [copied, setCopied] = createSignal(false)
  // Every file seen at this step, so a file kept by side shows as resolved
  // rather than vanishing.
  const [seen, setSeen] = createSignal<string[]>([...props.merge.files])
  // A rebase that stops again on a later commit starts a new count. The last
  // step named is kept, since an answer may leave it out.
  let lastStep = props.merge.rebase_step ?? null
  createEffect(() => {
    const step = props.merge.rebase_step ?? null
    if (step !== null && step !== lastStep) {
      const fresh = lastStep !== null
      lastStep = step
      if (fresh) {
        setSeen([...props.merge.files])
      }
    }
  })
  createEffect(() => {
    const files = props.merge.files
    setSeen((current) => [...current, ...files.filter((path) => !current.includes(path))])
  })
  const open = () => props.merge.files
  const resolved = () => seen().filter((path) => !open().includes(path))
  const busy = () => props.pending !== null
  const busyWith = (kind: ConflictAction['kind'], path?: string, side?: MergeSide) => {
    const action = props.pending
    if (!action || action.kind !== kind) {
      return false
    }
    if (action.kind === 'side') {
      return action.path === path && action.side === side
    }
    if (action.kind === 'all') {
      return action.side === side
    }
    return true
  }
  const otherSide = () => (props.sync ? "Keep the base's" : "Keep the target's")
  const step = () =>
    props.merge.rebase_step && props.merge.rebase_total
      ? `Commit ${props.merge.rebase_step} of ${props.merge.rebase_total}`
      : null

  const copy = () => {
    void navigator.clipboard.writeText(props.worktree.path).then(() => {
      setCopied(true)
      setTimeout(() => setCopied(false), 1500)
    })
  }

  return (
    <Dialog open onOpenChange={(next) => !next && !busy() && props.onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay class={styles.overlay} />
        <Dialog.Content class={styles.sheet} data-testid="conflict-panel">
          <header class={styles.header}>
            <Dialog.Title class={styles.title}>
              {props.sync ? 'Sync conflict' : 'Merge conflict'}
            </Dialog.Title>
            <Show when={step()}>{(text) => <span class={styles.step}>{text()}</span>}</Show>
            <Dialog.CloseButton class={styles.close} aria-label="Close">
              <XMark size={14} aria-hidden="true" />
            </Dialog.CloseButton>
          </header>

          <p class={styles.lede}>
            <Show
              when={props.sync}
              fallback={
                <>
                  Merging <code>{props.worktree.branch}</code> into <code>{props.target}</code>{' '}
                  stopped in the worktree. Nothing in the main checkout changed.
                </>
              }
            >
              Rebasing <code>{props.worktree.branch}</code> onto <code>{props.target}</code> stopped
              in the worktree. Continue finishes the sync; nothing lands anywhere.
            </Show>
          </p>

          <section class={styles.section}>
            <div class={styles.sectionHead}>
              <span class={styles.label}>Files</span>
              <span class={styles.progress} data-testid="conflict-progress">
                {resolved().length} of {seen().length} resolved
              </span>
            </div>
            <div class={styles.meter} aria-hidden="true">
              <div
                class={styles.meterFill}
                style={{
                  width: `${seen().length ? (resolved().length / seen().length) * 100 : 0}%`
                }}
              />
            </div>
            <ul class={styles.files} data-testid="conflict-files">
              <For each={seen()}>
                {(path) => (
                  <li class={styles.file} data-resolved={open().includes(path) ? undefined : ''}>
                    <div class={styles.fileHead}>
                      <Show
                        when={!open().includes(path)}
                        fallback={<span class={styles.dot} aria-label="Conflicted" />}
                      >
                        <Check size={12} class={styles.done} aria-label="Resolved" />
                      </Show>
                      <button
                        type="button"
                        class={styles.path}
                        title={`${openLabel()}: ${path}`}
                        onClick={() =>
                          reporting(
                            () => openPath({ sessionId: props.sessionId, path }),
                            props.sessionId
                          )
                        }
                      >
                        {path}
                      </button>
                    </div>
                    <Show when={open().includes(path)}>
                      <div class={styles.sides}>
                        <button
                          type="button"
                          class={styles.side}
                          disabled={busy()}
                          onClick={() => props.onSide(path, 'session')}
                        >
                          <Show
                            when={busyWith('side', path, 'session')}
                            fallback="Keep the session's"
                          >
                            <Busy>Keeping…</Busy>
                          </Show>
                        </button>
                        <button
                          type="button"
                          class={styles.side}
                          disabled={busy()}
                          onClick={() => props.onSide(path, 'target')}
                        >
                          <Show when={busyWith('side', path, 'target')} fallback={otherSide()}>
                            <Busy>Keeping…</Busy>
                          </Show>
                        </button>
                      </div>
                    </Show>
                  </li>
                )}
              </For>
            </ul>
            <Show when={open().length > 1}>
              <div class={styles.all}>
                <span class={styles.hint}>For all {open().length}:</span>
                <button
                  type="button"
                  class={styles.side}
                  disabled={busy()}
                  data-testid="conflict-all-session"
                  onClick={() => props.onAllSides('session')}
                >
                  <Show when={busyWith('all', undefined, 'session')} fallback="Keep the session's">
                    <Busy>Keeping…</Busy>
                  </Show>
                </button>
                <button
                  type="button"
                  class={styles.side}
                  disabled={busy()}
                  data-testid="conflict-all-target"
                  onClick={() => props.onAllSides('target')}
                >
                  <Show when={busyWith('all', undefined, 'target')} fallback={otherSide()}>
                    <Busy>Keeping…</Busy>
                  </Show>
                </button>
              </div>
            </Show>
          </section>

          <section class={styles.section}>
            <span class={styles.label}>Resolve by hand</span>
            <p class={styles.hint}>
              Edit the files in <code class={styles.mono}>{props.worktree.path}</code>, then press
              Continue.{' '}
              <button type="button" class={styles.link} onClick={copy}>
                {copied() ? 'Copied' : 'Copy path'}
              </button>{' '}
              ·{' '}
              <button
                type="button"
                class={styles.link}
                onClick={() =>
                  reporting(() => openPath({ sessionId: props.sessionId }), props.sessionId)
                }
              >
                {openLabel()}
              </button>
            </p>
          </section>

          <section class={styles.section}>
            <span class={styles.label}>Or hand it to the agent</span>
            <button
              type="button"
              class={styles.secondary}
              disabled={busy() || props.asked}
              data-testid="conflict-ask"
              onClick={() => props.onAsk()}
            >
              <Show when={busyWith('ask')} fallback="Ask the agent to resolve">
                <Busy>Asking…</Busy>
              </Show>
            </button>
            <Show when={props.asked}>
              <p class={styles.hint} data-testid="conflict-asked">
                Sent to the agent. When its turn ends, press <strong>Continue</strong>.
              </p>
            </Show>
          </section>

          <Show when={props.error}>
            <p class={styles.error} role="alert">
              {props.error}
            </p>
          </Show>

          <footer class={styles.footer}>
            <button
              type="button"
              class={styles.secondary}
              disabled={busy()}
              data-testid="conflict-abort"
              onClick={() => props.onAbort()}
            >
              <Show when={busyWith('abort')} fallback="Abort">
                <Busy>Aborting…</Busy>
              </Show>
            </button>
            <button
              type="button"
              class={styles.primary}
              disabled={busy()}
              data-testid="conflict-continue"
              title={
                open().length > 0
                  ? `${plural(open().length, 'file', 'files')} still ${open().length === 1 ? 'conflicts' : 'conflict'}; continue once they are fixed by hand`
                  : undefined
              }
              onClick={() => props.onContinue()}
            >
              <Show when={busyWith('continue')} fallback="Continue">
                <Busy>Continuing…</Busy>
              </Show>
            </button>
          </footer>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}
