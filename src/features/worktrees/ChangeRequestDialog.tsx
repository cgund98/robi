import { Dialog } from '@kobalte/core/dialog'
import { createSignal, onCleanup, onMount, Show } from 'solid-js'

import {
  draftChangeRequest,
  linkChangeRequest,
  openChangeRequest,
  type ChangeRequestStatus
} from '../../api/changeRequests'
import { Busy } from '../../components/ui/Spinner'
import styles from './Worktrees.module.css'

export type ChangeRequestDialogMode = 'open' | 'link'

export type ChangeRequestDialogProps = {
  sessionId: string
  mode: ChangeRequestDialogMode
  status: ChangeRequestStatus
  onClose: () => void
  onChanged: () => void
}

function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback
}

/**
 * Open a pull request for the session's branch, or link one that exists.
 *
 * Open starts from a model's draft that fills the repository's template; the
 * draft lands unless the user has typed. Submitting pushes first when the
 * remote is behind, then links the branch's open pull request if there is
 * one, and opens a new one otherwise. Mounted while it is open.
 */
export function ChangeRequestDialog(props: ChangeRequestDialogProps) {
  const noun = () => props.status.noun
  const [title, setTitle] = createSignal('')
  const [body, setBody] = createSignal('')
  const [target, setTarget] = createSignal(props.status.default_target)
  const [draft, setDraft] = createSignal(props.status.draft_default)
  const [reference, setReference] = createSignal('')
  const [typed, setTyped] = createSignal(false)
  const [drafting, setDrafting] = createSignal(false)
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)
  let alive = true
  onCleanup(() => {
    alive = false
  })

  onMount(() => {
    if (props.mode !== 'open') {
      return
    }
    setDrafting(true)
    draftChangeRequest(props.sessionId)
      .then((suggested) => {
        if (alive && !typed()) {
          setTitle(suggested.title)
          setBody(suggested.body)
        }
      })
      .catch(() => {
        // The fields stay empty for the user to write.
      })
      .finally(() => alive && setDrafting(false))
  })

  const keepOpen = (event: Event) => {
    if (busy()) {
      event.preventDefault()
    }
  }

  const submit = async (event: Event) => {
    event.preventDefault()
    if (busy()) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      if (props.mode === 'link') {
        await linkChangeRequest(props.sessionId, reference().trim())
      } else {
        await openChangeRequest(props.sessionId, {
          title: title().trim(),
          body: body(),
          target: target().trim() || null,
          draft: draft()
        })
      }
      props.onChanged()
      props.onClose()
    } catch (err) {
      setError(errorText(err, `Failed to ${props.mode} the ${noun()}`))
    } finally {
      setBusy(false)
    }
  }

  const canSubmit = () =>
    !busy() && (props.mode === 'link' ? Boolean(reference().trim()) : Boolean(title().trim()))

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
          class={props.mode === 'link' ? styles.panelSmall : styles.panel}
          data-testid="change-request-dialog"
          onEscapeKeyDown={keepOpen}
          onPointerDownOutside={keepOpen}
        >
          <Dialog.Title class={styles.heading}>
            {props.mode === 'link' ? `Link ${noun()}` : `Open ${noun()}`}
          </Dialog.Title>
          <form onSubmit={(event) => void submit(event)}>
            <Show
              when={props.mode === 'open'}
              fallback={
                <label class={styles.field}>
                  <span class={styles.label}>URL or number</span>
                  <input
                    class={styles.input}
                    type="text"
                    value={reference()}
                    placeholder="#123"
                    autocomplete="off"
                    spellcheck={false}
                    aria-label="Pull request URL or number"
                    data-testid="change-request-reference"
                    onInput={(event) => setReference(event.currentTarget.value)}
                  />
                </label>
              }
            >
              <p class={styles.hint}>
                <code>{props.status.branch}</code> into{' '}
                <code>{target() || props.status.default_target}</code>
                {props.status.project ? ` on ${props.status.project}` : ''}.{' '}
                {props.status.pushed && props.status.ahead === 0
                  ? 'The branch is pushed.'
                  : 'The branch is pushed first.'}
              </p>
              <label class={styles.field}>
                <span class={styles.label}>
                  Title
                  <Show when={drafting()}>
                    {' '}
                    <span class={styles.hint} data-testid="change-request-drafting">
                      <Busy>drafting…</Busy>
                    </span>
                  </Show>
                </span>
                <input
                  class={styles.input}
                  type="text"
                  value={title()}
                  placeholder={drafting() ? 'Drafting…' : ''}
                  aria-label="Title"
                  data-testid="change-request-title"
                  onInput={(event) => {
                    setTitle(event.currentTarget.value)
                    setTyped(true)
                  }}
                />
              </label>
              <label class={styles.field}>
                <span class={styles.label}>Description</span>
                <textarea
                  class={styles.message}
                  value={body()}
                  placeholder={drafting() ? 'Drafting…' : ''}
                  aria-label="Description"
                  data-testid="change-request-body"
                  onInput={(event) => {
                    setBody(event.currentTarget.value)
                    setTyped(true)
                  }}
                />
              </label>
              <label class={styles.field}>
                <span class={styles.label}>Into</span>
                <input
                  class={styles.input}
                  type="text"
                  value={target()}
                  autocomplete="off"
                  spellcheck={false}
                  aria-label="Target branch"
                  data-testid="change-request-target"
                  onInput={(event) => setTarget(event.currentTarget.value)}
                />
              </label>
              <label class={styles.check}>
                <input
                  type="checkbox"
                  checked={draft()}
                  data-testid="change-request-draft"
                  onChange={(event) => setDraft(event.currentTarget.checked)}
                />
                Open as a draft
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
                disabled={!canSubmit()}
                data-testid="change-request-submit"
              >
                <Show when={busy()} fallback={props.mode === 'link' ? 'Link' : `Open ${noun()}`}>
                  <Busy>{props.mode === 'link' ? 'Linking…' : 'Opening…'}</Busy>
                </Show>
              </button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}
