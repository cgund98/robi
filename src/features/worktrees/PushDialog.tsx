import { Dialog } from '@kobalte/core/dialog'
import { createResource, createSignal, Show } from 'solid-js'

import { getChangeRequest, pushBranch, type ChangeRequestStatus } from '../../api/changeRequests'
import { Busy } from '../../components/ui/Spinner'
import { createNextStep } from './nextStep'
import styles from './Worktrees.module.css'
import { plural } from './worktreeText'

export type PushDialogProps = {
  sessionId: string
  onClose: () => void
  /** Called after the push landed, with the status it returned. */
  onPushed: (status: ChangeRequestStatus, openRequestNext: boolean) => void
  /**
   * Called when the remote refused the push as not a fast-forward, with git's
   * words and whether the user asked for the pull request dialog next. The
   * caller asks before a force push.
   */
  onNeedsForce: (message: string | null, openRequestNext: boolean) => void
}

function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback
}

/** Why the branch cannot be pushed now, or null. */
export function pushBlocked(status: ChangeRequestStatus): string | null {
  if (!status.remote) {
    return 'This repository has no remote.'
  }
  if (status.uncommitted > 0) {
    return `${plural(status.uncommitted, 'file is', 'files are')} uncommitted. Commit first, then push.`
  }
  if (status.pushed && status.ahead === 0) {
    return `The branch is up to date with ${status.remote}.`
  }
  return null
}

/**
 * Push the session's branch, from the branch menu or after a commit or a
 * squash. It reads where the branch stands on its remote when it opens, and
 * offers "Then open a pull request" while the branch has none open, a choice
 * remembered on this machine. A push refused as not a fast-forward goes to
 * the force push confirmation; nothing is forced from here. Mounted while it
 * is open.
 */
export function PushDialog(props: PushDialogProps) {
  const [status] = createResource(() => getChangeRequest(props.sessionId))
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)
  const [openNext, setOpenNext] = createNextStep('push.openRequest')

  const noun = () => status()?.noun ?? 'pull request'
  const hasRequest = () => {
    const state = status()?.change_request?.state
    return state === 'open' || state === 'draft'
  }
  // Offered while nothing is open and the forge can open one.
  const canOpen = () => Boolean(status() && !hasRequest() && !status()!.unavailable)
  const chained = () => canOpen() && openNext()

  const keepOpen = (event: Event) => {
    if (busy()) {
      event.preventDefault()
    }
  }

  const push = async (event: Event) => {
    event.preventDefault()
    if (busy()) {
      return
    }
    setBusy(true)
    setError(null)
    const next = chained()
    try {
      const result = await pushBranch(props.sessionId)
      if (result.needs_force) {
        props.onNeedsForce(result.message ?? null, next)
        return
      }
      if (!result.pushed) {
        setError(result.message ?? 'The push was refused')
        return
      }
      props.onPushed(result.status, next)
    } catch (err) {
      setError(errorText(err, 'Failed to push'))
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
          data-testid="push-dialog"
          onEscapeKeyDown={keepOpen}
          onPointerDownOutside={keepOpen}
        >
          <Dialog.Title class={styles.heading}>Push branch</Dialog.Title>
          <Show
            when={status()}
            fallback={
              <Show
                when={status.error}
                fallback={
                  <p class={styles.hint} data-testid="push-reading">
                    <Busy>Reading the remote…</Busy>
                  </p>
                }
              >
                <p class={styles.error} role="alert">
                  {errorText(status.error, 'Failed to read the remote')}
                </p>
              </Show>
            }
          >
            {(current) => (
              <form onSubmit={(event) => void push(event)}>
                <p class={styles.hint} data-testid="push-summary">
                  <code>{current().branch}</code>
                  <Show when={current().remote}>
                    {(remote) => (
                      <>
                        {' '}
                        to <code>{remote()}</code>
                        {current().pushed
                          ? `, ${plural(current().ahead, 'commit', 'commits')} ahead.`
                          : ', a new branch there.'}
                      </>
                    )}
                  </Show>
                </p>
                <Show when={pushBlocked(current())}>
                  {(reason) => <p class={styles.warning}>{reason()}</p>}
                </Show>
                <Show when={canOpen()}>
                  <label class={styles.check}>
                    <input
                      type="checkbox"
                      checked={openNext()}
                      data-testid="push-open-request-next"
                      onChange={(event) => setOpenNext(event.currentTarget.checked)}
                    />
                    Then open a {noun()}
                  </label>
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
                    type="submit"
                    class={styles.primary}
                    disabled={busy() || Boolean(pushBlocked(current()))}
                    data-testid="push-submit"
                  >
                    <Show when={busy()} fallback="Push">
                      <Busy>Pushing…</Busy>
                    </Show>
                  </button>
                </div>
              </form>
            )}
          </Show>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}
