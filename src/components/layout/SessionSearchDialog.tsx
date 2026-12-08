import { Dialog } from '@kobalte/core/dialog'
import { createMemo, createSignal, For, Show } from 'solid-js'

import { sessionDisplayTitle, type ChatSession } from '../../api/sessions'
import { filterSessions, sessionMark, type SessionMark } from './recents'
import styles from './SessionSearchDialog.module.css'

export type SessionSearchDialogProps = {
  open: boolean
  sessions: ChatSession[]
  activeSessionId: string
  draftSelected?: boolean
  phaseBySession?: Record<string, string>
  onSelectSession: (id: string) => void
  onClose: () => void
}

/**
 * Search across this workspace's sessions.
 *
 * The field takes focus when the dialog opens, and an empty field lists the
 * sessions in the order the store holds them, newest first. Picking a row
 * selects it and closes the dialog.
 */
export function SessionSearchDialog(props: SessionSearchDialogProps) {
  const [query, setQuery] = createSignal('')
  let input: HTMLInputElement | undefined

  const rows = createMemo(() => filterSessions(props.sessions, query()))

  return (
    <Dialog
      open={props.open}
      onOpenChange={(next) => {
        if (!next) {
          setQuery('')
          props.onClose()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Overlay class={styles.overlay} />
        <Dialog.Content
          class={styles.panel}
          aria-label="Search sessions"
          onOpenAutoFocus={(event) => {
            event.preventDefault()
            input?.focus()
          }}
        >
          <Dialog.Title class={styles.heading}>Search sessions</Dialog.Title>
          <input
            ref={(element) => {
              input = element
            }}
            class={styles.input}
            type="search"
            value={query()}
            placeholder="Search sessions"
            aria-label="Search sessions"
            autocomplete="off"
            onInput={(event) => setQuery(event.currentTarget.value)}
          />
          <Show when={rows().length > 0} fallback={<p class={styles.empty}>No sessions match.</p>}>
            <ul class={styles.list}>
              <For each={rows()}>
                {(session) => (
                  <ResultRow
                    session={session}
                    active={!props.draftSelected && session.id === props.activeSessionId}
                    mark={sessionMark(session, props.phaseBySession?.[session.id])}
                    onSelect={(id) => {
                      setQuery('')
                      props.onSelectSession(id)
                      props.onClose()
                    }}
                  />
                )}
              </For>
            </ul>
          </Show>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}

function ResultRow(props: {
  session: ChatSession
  active: boolean
  mark: SessionMark
  onSelect: (id: string) => void
}) {
  const title = () => sessionDisplayTitle(props.session)

  return (
    <li>
      <button
        type="button"
        class={props.active ? `${styles.row} ${styles.rowActive}` : styles.row}
        onClick={() => props.onSelect(props.session.id)}
        title={title()}
        aria-current={props.active ? 'page' : undefined}
      >
        <Mark kind={props.mark} />
        <span class={styles.title}>{title()}</span>
        <Show when={props.mark === 'awaiting'}>
          <span class={styles.markLabel}>Needs approval</span>
        </Show>
        <Show when={props.mark === 'running'}>
          <span class={styles.markLabel}>Running</span>
        </Show>
      </button>
    </li>
  )
}

function Mark(props: { kind: SessionMark }) {
  return (
    <Show when={props.kind !== 'idle'}>
      <Show when={props.kind === 'running'} fallback={<span class={styles.approvalDot} />}>
        <span class={styles.spinner} />
      </Show>
    </Show>
  )
}
