import { Dialog } from '@kobalte/core/dialog'
import { createSignal, Show } from 'solid-js'
import { Busy } from '../../components/ui/Spinner'

import { renameWorktreeBranch } from '../../api/worktrees'
import styles from './Worktrees.module.css'

export type RenameBranchDialogProps = {
  sessionId: string
  branch: string
  onClose: () => void
}

/**
 * Rename the session's branch to a name the user types, such as a ticket key.
 * The server checks the name against git, the branch pattern, and the other
 * sessions, and refuses once the branch has been pushed. A typed name is never
 * renamed from the chat's title afterwards. Mounted while it is open, so each
 * open starts from the current branch.
 */
export function RenameBranchDialog(props: RenameBranchDialogProps) {
  const [name, setName] = createSignal(props.branch)
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)

  const keepOpen = (event: Event) => {
    if (busy()) {
      event.preventDefault()
    }
  }

  const submit = async (event: Event) => {
    event.preventDefault()
    const next = name().trim()
    if (!next || busy()) {
      return
    }
    if (next === props.branch) {
      props.onClose()
      return
    }
    setBusy(true)
    setError(null)
    try {
      await renameWorktreeBranch(props.sessionId, next)
      props.onClose()
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to rename the branch')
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
          data-testid="rename-branch-dialog"
          onEscapeKeyDown={keepOpen}
          onPointerDownOutside={keepOpen}
        >
          <Dialog.Title class={styles.heading}>Rename branch</Dialog.Title>
          <form onSubmit={(event) => void submit(event)}>
            <label class={styles.field}>
              <span class={styles.label}>Branch name</span>
              <input
                class={styles.input}
                type="text"
                value={name()}
                placeholder="ENG-123"
                autocomplete="off"
                spellcheck={false}
                aria-label="Branch name"
                data-testid="rename-branch-input"
                onInput={(event) => setName(event.currentTarget.value)}
              />
            </label>
            <p class={styles.hint}>
              Used as typed, with no prefix. Robi will not rename it from the chat title, and it
              cannot be renamed here once it has been pushed.
            </p>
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
                disabled={busy() || !name().trim()}
                data-testid="rename-branch-submit"
              >
                <Show when={busy()} fallback="Rename">
                  <Busy>Renaming…</Busy>
                </Show>
              </button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}
