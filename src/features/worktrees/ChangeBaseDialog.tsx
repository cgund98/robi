import { Dialog } from '@kobalte/core/dialog'
import { createSignal, For, onCleanup, onMount, Show } from 'solid-js'
import { Busy } from '../../components/ui/Spinner'

import { changeWorktreeBase, previewMerge } from '../../api/worktrees'
import { announceSync } from '../../state/statusNotes'
import { worktrees } from '../../state/worktreeStore'
import styles from './Worktrees.module.css'

export type ChangeBaseDialogProps = {
  sessionId: string
  /** The current base, such as `feat/login` or `origin/main`. */
  base: string
  onClose: () => void
  /** After the rebase, or after it stopped on a conflict. */
  onChanged: () => void
}

/**
 * Pick a new base branch and rebase the session's branch onto it. Only the
 * commits after the old base move, so a base that was merged and deleted is
 * not replayed. A conflict shows as the merge card once the row is read
 * again. Mounted while it is open.
 */
export function ChangeBaseDialog(props: ChangeBaseDialogProps) {
  const [base, setBase] = createSignal('')
  const [typed, setTyped] = createSignal(false)
  const [branches, setBranches] = createSignal<string[]>([])
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)
  const listId = `change-base-${props.sessionId}`

  // The local branches, and the main checkout's branch as the starting value.
  onMount(() => {
    const controller = new AbortController()
    onCleanup(() => controller.abort())
    previewMerge(props.sessionId, {}, controller.signal)
      .then((preview) => {
        setBranches(preview.branches.map((branch) => branch.name))
        if (!typed() && preview.host_branch) {
          setBase(preview.host_branch)
        }
      })
      .catch(() => {})
  })

  const keepOpen = (event: Event) => {
    if (busy()) {
      event.preventDefault()
    }
  }

  const submit = async (event: Event) => {
    event.preventDefault()
    const next = base().trim()
    if (!next || busy()) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      const status = await changeWorktreeBase(props.sessionId, next)
      announceSync(status)
      worktrees.noteMergeStatus(props.sessionId, status)
      props.onChanged()
      props.onClose()
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to change the base')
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
          data-testid="change-base-dialog"
          onEscapeKeyDown={keepOpen}
          onPointerDownOutside={keepOpen}
        >
          <Dialog.Title class={styles.heading}>Change base</Dialog.Title>
          <form onSubmit={(event) => void submit(event)}>
            <label class={styles.field}>
              <span class={styles.label}>New base</span>
              <input
                class={styles.input}
                type="text"
                value={base()}
                placeholder="main"
                list={listId}
                autocomplete="off"
                spellcheck={false}
                aria-label="New base"
                data-testid="change-base-input"
                onInput={(event) => {
                  setTyped(true)
                  setBase(event.currentTarget.value)
                }}
              />
              <datalist id={listId}>
                <For each={branches()}>{(name) => <option value={name} />}</For>
              </datalist>
            </label>
            <p class={styles.hint}>
              Now based on <code>{props.base || 'HEAD'}</code>. Your commits since then are rebased
              onto the new base; the old base's own commits are left behind. A remote branch such as{' '}
              <code>origin/main</code> is fetched first. Commit first.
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
                disabled={busy() || !base().trim()}
                data-testid="change-base-submit"
              >
                <Show when={busy()} fallback="Rebase onto it">
                  <Busy>Rebasing…</Busy>
                </Show>
              </button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}
