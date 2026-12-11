import { Dialog } from '@kobalte/core/dialog'
import { createSignal, Show } from 'solid-js'

import { pushBranch, type ChangeRequestStatus } from '../../api/changeRequests'
import { Busy } from '../../components/ui/Spinner'
import styles from './Worktrees.module.css'

export type ForcePushDialogProps = {
  sessionId: string
  branch: string
  remote: string
  /** Git's words from the refused push. */
  message: string | null
  onClose: () => void
  /** Called after the forced push landed, with the status it returned. */
  onPushed: (status: ChangeRequestStatus) => void
}

/**
 * Asked after a push was refused as not a fast-forward, as after a squash.
 * Nothing is sent until the user presses Force push, and the confirmation
 * covers that one push. The server forces with `--force-with-lease
 * --force-if-includes`, so a remote that moved since the last fetch is
 * refused rather than overwritten.
 */
export function ForcePushDialog(props: ForcePushDialogProps) {
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)

  const keepOpen = (event: Event) => {
    if (busy()) {
      event.preventDefault()
    }
  }

  const force = async () => {
    setBusy(true)
    setError(null)
    try {
      const result = await pushBranch(props.sessionId, true)
      if (result.pushed) {
        props.onPushed(result.status)
        props.onClose()
      } else {
        setError(result.message ?? 'The push was refused')
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to push')
    } finally {
      setBusy(false)
    }
  }

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next && !busy()) {
          props.onClose()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Overlay class={styles.overlay} />
        <Dialog.Content
          class={styles.panelSmall}
          data-testid="force-push-dialog"
          onEscapeKeyDown={keepOpen}
          onPointerDownOutside={keepOpen}
        >
          <Dialog.Title class={styles.heading}>
            Force push <code>{props.branch}</code>?
          </Dialog.Title>
          <p class={styles.warning}>
            This replaces the branch on <code>{props.remote}</code> with your local branch. Any
            commits on the remote branch that are not in your local branch, including ones someone
            else pushed, will be lost. This cannot be undone from robi.
          </p>
          <Show when={props.message}>
            {(message) => <pre class={styles.files}>{message()}</pre>}
          </Show>
          <Show when={error()}>
            <p class={styles.error} role="alert">
              {error()}
            </p>
          </Show>
          <div class={styles.actions}>
            <button
              type="button"
              class={styles.button}
              disabled={busy()}
              onClick={() => props.onClose()}
            >
              Cancel
            </button>
            <button
              type="button"
              class={styles.danger}
              disabled={busy()}
              data-testid="force-push-confirm"
              onClick={() => void force()}
            >
              <Show when={busy()} fallback="Force push">
                <Busy>Force pushing…</Busy>
              </Show>
            </button>
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}
