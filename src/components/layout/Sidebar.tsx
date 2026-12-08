import { useNavigate } from '@solidjs/router'
import { Cog, MagnifyingGlass, PencilSquare, Squares } from '../ui/icons'
import { createEffect, createMemo, createSignal, For, Show } from 'solid-js'

import { sessionDisplayTitle, type ChatSession } from '../../api/sessions'
import styles from './Sidebar.module.css'
import { sessionMark, type SessionMark } from './recents'
import { SessionSearchDialog } from './SessionSearchDialog'
import { WorkspaceSwitcher } from './WorkspaceSwitcher'
import { workspaces } from '../../state/workspaceStore'

/** Rows the column shows before it asks for a click. */
const INITIAL_VISIBLE = 5
const SHOW_MORE_STEP = 10

export type SidebarProps = {
  sessions: ChatSession[]
  activeSessionId: string
  draftSelected?: boolean
  /** The phase of a turn in that session, when it is not on screen. */
  phaseBySession?: Record<string, string>
  disabled?: boolean
  onSelectSession: (id: string) => void
  onNewSession: () => void
  onRenameSession: (id: string) => void
  onDeleteSession: (id: string) => void
}

/**
 * The permanent left column: the workspace, New chat, Search, Workspaces, and
 * the sessions in this workspace.
 *
 * The list keeps the store's order, newest first. It starts at
 * `INITIAL_VISIBLE` rows and grows by `SHOW_MORE_STEP` each click. A selected
 * session below the fold pulls the window down to it, so opening a chat never
 * hides the row you just clicked. Search covers the rest: its dialog lists every
 * session.
 */
export function Sidebar(props: SidebarProps) {
  const navigate = useNavigate()
  const [searchOpen, setSearchOpen] = createSignal(false)
  const [visibleCount, setVisibleCount] = createSignal(INITIAL_VISIBLE)

  let previousWorkspace = workspaces.activeWorkspaceId
  createEffect(() => {
    const active = workspaces.activeWorkspaceId
    if (active === previousWorkspace) {
      return
    }
    previousWorkspace = active
    setVisibleCount(INITIAL_VISIBLE)
  })

  // The open session stays visible however deep it sits in the list.
  const shownCount = createMemo(() => {
    const activeIndex = props.sessions.findIndex(
      (session) => !props.draftSelected && session.id === props.activeSessionId
    )
    return Math.max(visibleCount(), activeIndex + 1)
  })
  const visible = createMemo(() => props.sessions.slice(0, shownCount()))
  const hiddenCount = () => props.sessions.length - visible().length

  return (
    <aside id="session-sidebar" class={styles.sidebar} aria-label="Sessions">
      <WorkspaceSwitcher />

      <button
        type="button"
        class={`${styles.navLink} ${props.draftSelected ? styles.navLinkActive : ''}`}
        onClick={() => props.onNewSession()}
        disabled={props.disabled}
        aria-current={props.draftSelected ? 'page' : undefined}
      >
        <span class={styles.navIcon} aria-hidden="true">
          <PencilSquare size={18} />
        </span>
        New chat
      </button>

      <button
        type="button"
        class={styles.navLink}
        disabled={props.disabled}
        onClick={() => setSearchOpen(true)}
      >
        <span class={styles.navIcon} aria-hidden="true">
          <MagnifyingGlass size={18} />
        </span>
        Search
      </button>

      <button
        type="button"
        class={styles.navLink}
        disabled={props.disabled}
        onClick={() => navigate('/workspaces')}
      >
        <span class={styles.navIcon} aria-hidden="true">
          <Squares size={18} />
        </span>
        Workspaces
      </button>

      <div class={styles.section}>
        <div class={styles.sectionLabel}>Recents</div>
        <ul class={styles.sessionList}>
          <For each={visible()}>
            {(session) => (
              <SessionRow
                session={session}
                active={!props.draftSelected && session.id === props.activeSessionId}
                mark={sessionMark(session, props.phaseBySession?.[session.id])}
                disabled={props.disabled ?? false}
                onSelect={props.onSelectSession}
                onRename={props.onRenameSession}
                onDelete={props.onDeleteSession}
              />
            )}
          </For>
        </ul>
        <Show when={hiddenCount() > 0}>
          <button
            type="button"
            class={styles.showMore}
            onClick={() => setVisibleCount(shownCount() + SHOW_MORE_STEP)}
            disabled={props.disabled}
          >
            Show more
          </button>
        </Show>
      </div>

      <div class={styles.footer}>
        <button
          type="button"
          class={styles.navLink}
          disabled={props.disabled}
          onClick={() => navigate('/settings/general')}
        >
          <span class={styles.navIcon} aria-hidden="true">
            <Cog size={18} />
          </span>
          Settings
        </button>
      </div>
      <SessionSearchDialog
        open={searchOpen()}
        sessions={props.sessions}
        activeSessionId={props.activeSessionId}
        draftSelected={props.draftSelected}
        phaseBySession={props.phaseBySession}
        onSelectSession={props.onSelectSession}
        onClose={() => setSearchOpen(false)}
      />
    </aside>
  )
}

function SessionRow(props: {
  session: ChatSession
  active: boolean
  mark: SessionMark
  disabled: boolean
  onSelect: (id: string) => void
  onRename: (id: string) => void
  onDelete: (id: string) => void
}) {
  const title = () => sessionDisplayTitle(props.session)

  return (
    <li class={styles.sessionRow}>
      <button
        type="button"
        class={`${styles.sessionButton} ${props.active ? styles.sessionButtonActive : ''}`}
        onClick={() => props.onSelect(props.session.id)}
        title={
          props.mark === 'running'
            ? `${title()} (running)`
            : props.mark === 'awaiting'
              ? `${title()} (needs approval)`
              : title()
        }
        aria-label={
          props.mark === 'running'
            ? `${title()}, agent running`
            : props.mark === 'awaiting'
              ? `${title()}, waiting on approval`
              : undefined
        }
        aria-current={props.active ? 'page' : undefined}
        disabled={props.disabled}
      >
        <Mark kind={props.mark} />
        <span class={styles.sessionTitle}>{title()}</span>
      </button>
      <div class={styles.sessionActions}>
        <button
          type="button"
          class={styles.sessionAction}
          onClick={() => props.onRename(props.session.id)}
          disabled={props.disabled}
          title="Rename"
          aria-label={`Rename ${title()}`}
        >
          ✎
        </button>
        <button
          type="button"
          class={styles.sessionAction}
          onClick={() => props.onDelete(props.session.id)}
          disabled={props.disabled}
          title="Delete"
          aria-label={`Delete ${title()}`}
        >
          ×
        </button>
      </div>
    </li>
  )
}

function Mark(props: { kind: SessionMark }) {
  return (
    <Show when={props.kind !== 'idle'}>
      <Show when={props.kind === 'running'} fallback={<ApprovalDot />}>
        <RunningSpinner />
      </Show>
    </Show>
  )
}

function RunningSpinner() {
  return <span class={styles.spinner} aria-hidden="true" />
}

function ApprovalDot() {
  return <span class={styles.approvalDot} aria-hidden="true" />
}
