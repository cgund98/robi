import { Dialog } from '@kobalte/core/dialog'
import { createResource, Show } from 'solid-js'

import { getWorktree, type Worktree } from '../../api/sessions'
import styles from './DeleteSessionDialog.module.css'

/** States with a tree on disk that the delete removes. */
const HOLDS_A_TREE = new Set(['preparing', 'awaiting_setup', 'ready', 'setup_failed', 'removing'])

function plural(count: number, one: string, many: string): string {
  return `${count} ${count === 1 ? one : many}`
}

export function DeleteSessionDialog(props: {
  open: boolean
  title: string
  /** The session's id and worktree row, to say what the delete removes. */
  sessionId?: string
  worktree?: Worktree | null
  running: boolean
  busy: boolean
  error: string | null
  onCancel: () => void
  onDelete: () => void
}) {
  const hasTree = () =>
    Boolean(
      props.open && props.sessionId && props.worktree && HOLDS_A_TREE.has(props.worktree.state)
    )
  // Read on open: the counts change while the agent works, so the row's copy
  // would be stale. A failed read leaves the plain notice.
  const [detail] = createResource(
    () => (hasTree() ? props.sessionId : null),
    (id) => getWorktree(id).catch(() => null)
  )

  function keepOpen(event: Event) {
    if (props.busy) {
      event.preventDefault()
    }
  }

  return (
    <Dialog
      open={props.open}
      onOpenChange={(next) => {
        if (!next && !props.busy) {
          props.onCancel()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Overlay class={styles.overlay} />
        <Dialog.Content
          class={styles.panel}
          onEscapeKeyDown={keepOpen}
          onPointerDownOutside={keepOpen}
        >
          <Dialog.Title class={styles.heading}>Delete chat</Dialog.Title>
          <p class={styles.body}>
            Delete <span class={styles.name}>“{props.title}”</span>? This cannot be undone.
          </p>
          <Show when={hasTree() && props.worktree}>
            {(worktree) => (
              <>
                <Show when={(detail()?.uncommitted ?? 0) > 0}>
                  <p class={styles.warning} role="alert">
                    {plural(detail()?.uncommitted ?? 0, 'uncommitted file', 'uncommitted files')} in
                    its worktree will be lost.
                  </p>
                </Show>
                <p class={styles.running}>
                  <Show
                    when={(detail()?.commits ?? 0) > 0}
                    fallback={
                      <>
                        Its worktree and branch <code>{worktree().branch}</code> are removed.
                      </>
                    }
                  >
                    Its worktree is removed. Branch <code>{worktree().branch}</code> has{' '}
                    {plural(detail()?.commits ?? 0, 'commit', 'commits')} and is kept.
                  </Show>{' '}
                  This continues in the background.
                </p>
              </>
            )}
          </Show>
          <Show when={props.running}>
            <p class={styles.running}>A running turn will be stopped.</p>
          </Show>
          <Show when={props.error}>
            <p class={styles.error} role="alert">
              {props.error}
            </p>
          </Show>
          <div class={styles.actions}>
            <button
              type="button"
              class={styles.cancel}
              onClick={() => props.onCancel()}
              disabled={props.busy}
            >
              Cancel
            </button>
            <button
              type="button"
              class={styles.delete}
              onClick={() => props.onDelete()}
              disabled={props.busy}
            >
              <Show when={props.busy}>
                <span class={styles.spinner} aria-hidden="true" />
              </Show>
              Delete
            </button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}
