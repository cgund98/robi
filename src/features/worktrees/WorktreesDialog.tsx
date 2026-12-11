import { Dialog } from '@kobalte/core/dialog'
import { createMemo, createSignal, For, Show } from 'solid-js'

import {
  removeOrphan,
  removeWorktree,
  type Orphan,
  type WorktreeEntry,
  type WorktreeList
} from '../../api/worktrees'
import { worktrees } from '../../state/worktreeStore'
import { cleanupText, clearCleanupStep } from '../chat/cleanupSteps'
import { RemoveWorktreeDialog } from './RemoveWorktreeDialog'
import styles from './Worktrees.module.css'
import {
  countsText,
  entryTitle,
  HOLDS_A_TREE,
  idleText,
  inProgressText,
  pruneText,
  STATE_LABEL
} from './worktreeText'

export type WorktreesDialogProps = {
  /** Open a session in the chat pane. The dialog closes first. */
  onOpenSession: (sessionId: string) => void
  /** Called once a removal has started, so the session row is read again. */
  onRemoved?: (sessionId: string) => void
}

function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback
}

/**
 * Every session worktree in the open workspace: the cap, the idle rule, one row
 * per tree with its counts, and the leftover directories no session owns.
 * Open state lives in the worktree store, so the sidebar, the window-bar chip,
 * and the cap error all open the same dialog.
 */
export function WorktreesDialog(props: WorktreesDialogProps) {
  const [removing, setRemoving] = createSignal<WorktreeEntry | null>(null)
  const [busy, setBusy] = createSignal(false)
  const [removeError, setRemoveError] = createSignal<string | null>(null)
  const [orphanBusy, setOrphanBusy] = createSignal<string | null>(null)
  const [rowError, setRowError] = createSignal<string | null>(null)

  const list = () => worktrees.list
  // Read once per list, so idle times do not drift between rows.
  const now = createMemo(() => {
    void list()
    return Date.now()
  })

  const close = () => {
    setRowError(null)
    worktrees.closeList()
  }

  const confirmRemove = async () => {
    const entry = removing()
    if (!entry) {
      return
    }
    setBusy(true)
    setRemoveError(null)
    try {
      clearCleanupStep(entry.session_id)
      await removeWorktree(entry.session_id)
      setRemoving(null)
      props.onRemoved?.(entry.session_id)
      void worktrees.load(worktrees.workspaceId)
    } catch (err) {
      setRemoveError(errorText(err, 'Failed to remove the worktree'))
    } finally {
      setBusy(false)
    }
  }

  const dropOrphan = async (orphan: Orphan) => {
    const workspaceId = worktrees.workspaceId
    if (!workspaceId) {
      return
    }
    setOrphanBusy(orphan.name)
    setRowError(null)
    try {
      await removeOrphan(workspaceId, orphan.name)
      void worktrees.load(workspaceId)
    } catch (err) {
      setRowError(errorText(err, `Failed to remove ${orphan.name}`))
    } finally {
      setOrphanBusy(null)
    }
  }

  return (
    <>
      <Dialog
        open={worktrees.listOpen}
        onOpenChange={(next) => {
          if (!next) {
            close()
          }
        }}
      >
        <Dialog.Portal>
          <Dialog.Overlay class={styles.overlay} />
          <Dialog.Content class={styles.panel} data-testid="worktrees-dialog">
            <Dialog.Title class={styles.heading}>Worktrees</Dialog.Title>
            <Show
              when={list()}
              fallback={
                <p class={styles.empty}>
                  {worktrees.error ?? (worktrees.loading ? 'Loading worktrees…' : 'No worktrees.')}
                </p>
              }
            >
              {(current) => (
                <>
                  <p class={styles.subhead} data-testid="worktrees-summary">
                    {current().used} of {current().max} worktrees ·{' '}
                    {current().idle_days > 0
                      ? `Idle trees are removed after ${current().idle_days} ${
                          current().idle_days === 1 ? 'day' : 'days'
                        }`
                      : 'Idle trees are kept'}
                  </p>
                  <div class={styles.scroll}>
                    <Show
                      when={current().worktrees.length > 0}
                      fallback={<p class={styles.empty}>No session has a worktree yet.</p>}
                    >
                      <ul class={styles.list}>
                        <For each={current().worktrees}>
                          {(entry) => (
                            <EntryRow
                              entry={entry}
                              list={current()}
                              now={now()}
                              onOpen={() => {
                                close()
                                props.onOpenSession(entry.session_id)
                              }}
                              onMerge={() => {
                                close()
                                worktrees.openMerge(entry.session_id)
                              }}
                              onRemove={() => {
                                setRemoveError(null)
                                setRemoving(entry)
                              }}
                            />
                          )}
                        </For>
                      </ul>
                    </Show>
                    <Show when={current().orphans.length > 0}>
                      <p class={styles.sectionLabel}>Leftover directories</p>
                      <ul class={styles.list} data-testid="worktree-orphans">
                        <For each={current().orphans}>
                          {(orphan) => (
                            <li class={styles.row}>
                              <div class={styles.rowMain}>
                                <span class={styles.rowTitle}>
                                  <span class={`${styles.rowTitleText} ${styles.mono}`}>
                                    {orphan.name}
                                  </span>
                                  <Show when={orphan.missing}>
                                    <span class={styles.tag}>Directory gone</span>
                                  </Show>
                                  <Show when={orphan.registered}>
                                    <span class={styles.tag}>Known to git</span>
                                  </Show>
                                </span>
                                <span class={`${styles.meta} ${styles.mono}`}>{orphan.path}</span>
                              </div>
                              <div class={styles.rowActions}>
                                <button
                                  type="button"
                                  class={styles.danger}
                                  disabled={orphanBusy() !== null}
                                  onClick={() => void dropOrphan(orphan)}
                                >
                                  Remove
                                </button>
                              </div>
                            </li>
                          )}
                        </For>
                      </ul>
                    </Show>
                  </div>
                </>
              )}
            </Show>
            <Show when={rowError()}>
              <p class={styles.error} role="alert">
                {rowError()}
              </p>
            </Show>
            <div class={styles.actions}>
              <button type="button" class={styles.button} onClick={close}>
                Close
              </button>
            </div>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog>
      <Show when={removing()}>
        {(entry) => (
          <RemoveWorktreeDialog
            open
            title={entryTitle(entry())}
            branch={entry().worktree.branch}
            uncommitted={entry().uncommitted}
            busy={busy()}
            error={removeError()}
            onCancel={() => setRemoving(null)}
            onRemove={() => void confirmRemove()}
          />
        )}
      </Show>
    </>
  )
}

function EntryRow(props: {
  entry: WorktreeEntry
  list: WorktreeList
  now: number
  onOpen: () => void
  onMerge: () => void
  onRemove: () => void
}) {
  const state = () => props.entry.worktree.state
  const holdsTree = () => HOLDS_A_TREE.has(state())
  const counts = () => countsText(props.entry, props.list.host_branch)
  const idle = () => (holdsTree() ? idleText(props.entry.last_active_at, props.now) : null)
  const prune = () => pruneText(props.entry.prune_at, props.now)
  const meta = () =>
    state() === 'removing'
      ? cleanupText(props.entry.session_id, 'remove')
      : [STATE_LABEL[state()] ?? state(), idle(), prune()].filter((part) => part).join(' · ')
  const inProgress = () => inProgressText(props.entry.in_progress)
  const canMerge = () =>
    state() === 'ready' && props.entry.on_disk && !props.entry.worktree.merge_target
  const canRemove = () => !['removing', 'removed', 'merged'].includes(state())

  return (
    <li class={styles.row} data-testid="worktree-row">
      <div class={styles.rowMain}>
        <span class={styles.rowTitle}>
          <span class={styles.rowTitleText}>{entryTitle(props.entry)}</span>
          <Show when={holdsTree() && !props.entry.on_disk}>
            <span
              class={styles.tagWarn}
              title="The directory is gone. Sending another message recreates it."
            >
              Missing
            </span>
          </Show>
          <Show when={inProgress()}>{(text) => <span class={styles.tagWarn}>{text()}</span>}</Show>
          <Show when={props.entry.worktree.merge_target}>
            {(target) => <span class={styles.tagWarn}>Merging into {target()}</span>}
          </Show>
        </span>
        <span class={styles.branch}>{props.entry.worktree.branch}</span>
        <span class={styles.meta}>{meta()}</span>
        <Show when={counts()}>
          <span class={styles.meta}>{counts()}</span>
        </Show>
        <Show when={!holdsTree() && props.entry.worktree.message}>
          {(message) => <p class={styles.note}>{message()}</p>}
        </Show>
      </div>
      <div class={styles.rowActions}>
        <button type="button" class={styles.button} onClick={() => props.onOpen()}>
          Open session
        </button>
        <Show when={canMerge()}>
          <button type="button" class={styles.button} onClick={() => props.onMerge()}>
            Merge into branch…
          </button>
        </Show>
        <Show when={canRemove()}>
          <button type="button" class={styles.danger} onClick={() => props.onRemove()}>
            Remove…
          </button>
        </Show>
      </div>
    </li>
  )
}
