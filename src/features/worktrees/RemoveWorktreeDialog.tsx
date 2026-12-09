import { Dialog } from '@kobalte/core/dialog'
import { Show } from 'solid-js'

import styles from './Worktrees.module.css'
import { plural } from './worktreeText'

export type RemoveWorktreeDialogProps = {
  open: boolean
  title: string
  branch: string
  /** Uncommitted paths in the tree. Null when the list could not count them. */
  uncommitted: number | null | undefined
  busy: boolean
  error: string | null
  onCancel: () => void
  onRemove: () => void
}

/**
 * Confirm taking a session's tree off disk. It names what is kept: the chat,
 * the branch, and the uncommitted work, which comes back on the next send.
 */
export function RemoveWorktreeDialog(props: RemoveWorktreeDialogProps) {
  const keepOpen = (event: Event) => {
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
          class={styles.panelSmall}
          data-testid="remove-worktree-dialog"
          onEscapeKeyDown={keepOpen}
          onPointerDownOutside={keepOpen}
        >
          <Dialog.Title class={styles.heading}>Remove worktree</Dialog.Title>
          <p class={styles.subhead}>{props.title}</p>
          <p class={styles.body}>
            The chat and branch <code>{props.branch}</code> are kept.{' '}
            <Show
              when={(props.uncommitted ?? 0) > 0}
              fallback={<>Sending another message recreates the worktree.</>}
            >
              {plural(props.uncommitted ?? 0, 'uncommitted file is', 'uncommitted files are')} saved
              and restored when you send again.
            </Show>
          </p>
          <Show when={props.error}>
            <p class={styles.error} role="alert">
              {props.error}
            </p>
          </Show>
          <div class={styles.actions}>
            <button
              type="button"
              class={styles.button}
              disabled={props.busy}
              onClick={() => props.onCancel()}
            >
              Cancel
            </button>
            <button
              type="button"
              class={styles.danger}
              disabled={props.busy}
              onClick={() => props.onRemove()}
            >
              Remove worktree
            </button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}
