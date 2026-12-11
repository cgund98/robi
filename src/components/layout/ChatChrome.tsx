import { useIsRouting, useLocation, useNavigate } from '@solidjs/router'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { createEffect, createMemo, createSignal, onCleanup, onMount, Show, untrack } from 'solid-js'

import { listModels, type CatalogModel } from '../../api/models'
import {
  sessionDisplayTitle,
  type AgentMode,
  type ChatSession,
  type SandboxChoice
} from '../../api/sessions'
import { draftBlockedReason, sandboxNeedsWorktree } from '../../features/sandbox/requirements'
import { getSettings, SETTING_KEYS } from '../../api/settings'
import styles from './AppLayout.module.css'
import { Sidebar } from './Sidebar'
import { SidebarStrip } from './SidebarStrip'
import { sessionMark } from './recents'
import { sessionMode, type AgentPhase, DRAFT_BUSY } from '../../state/chatStore'
import { useAgentEvents } from '../../features/chat/useAgentEvents'
import { chat } from '../../state/chatStore'
import { sidebar } from '../../state/sidebarStore'
import { workspaces } from '../../state/workspaceStore'
import { ChatPanel } from '../../features/chat/ChatPanel'
import { cleanupText, clearCleanupStep } from '../../features/chat/cleanupSteps'
import { FilePreview } from '../../features/editor/FilePreview'
import { Composer } from '../../features/chat/Composer'
import { DeleteSessionDialog } from '../../features/chat/DeleteSessionDialog'
import { EmptyGreeting } from '../../features/chat/EmptyGreeting'
import { NewChatOptions } from '../../features/chat/NewChatOptions'
import { ManageWorktreesButton } from '../../features/chat/ManageWorktreesButton'
import { RenameSessionDialog } from '../../features/chat/RenameSessionDialog'
import { MergeDialog } from '../../features/worktrees/MergeDialog'
import { useWorktreeSync } from '../../features/worktrees/useWorktreeSync'
import { WorktreesDialog } from '../../features/worktrees/WorktreesDialog'
import { worktrees } from '../../state/worktreeStore'
import { ErrorNotices } from './ErrorNotices'
import { TopBar } from './TopBar'

type ModeDefault = { model: string | null; effort: string | null }

const MODE_SETTING_KEYS: Record<AgentMode, { model: string; effort: string }> = {
  ask: { model: SETTING_KEYS.modelAsk, effort: SETTING_KEYS.reasoningEffortAsk },
  plan: { model: SETTING_KEYS.modelPlan, effort: SETTING_KEYS.reasoningEffortPlan },
  agent: { model: SETTING_KEYS.modelAgent, effort: SETTING_KEYS.reasoningEffortAgent }
}

/**
 * Chat shell: the bar (or, in the legacy layout, the sidebar and header), and
 * the welcome, thread, or plan pane.
 */
export function ChatChrome() {
  const navigate = useNavigate()
  const location = useLocation()
  const isRouting = useIsRouting()
  const [renameId, setRenameId] = createSignal<string | null>(null)
  const [renameError, setRenameError] = createSignal<string | null>(null)
  const [deleteId, setDeleteId] = createSignal<string | null>(null)
  const [deleteError, setDeleteError] = createSignal<string | null>(null)
  const [models, setModels] = createSignal<CatalogModel[]>([])
  const [fallbackModelId, setFallbackModelId] = createSignal('glm-5.3')
  const [fallbackEffort, setFallbackEffort] = createSignal<string | null>(null)
  const [modeDefaults, setModeDefaults] = createSignal<Record<AgentMode, ModeDefault>>({
    ask: { model: null, effort: null },
    plan: { model: null, effort: null },
    agent: { model: null, effort: null }
  })

  useAgentEvents()
  useWorktreeSync()

  onMount(() => {
    void workspaces.loadWorkspaces()
    let cancelled = false
    void listModels()
      .then((next) => {
        if (!cancelled) {
          setModels(next)
        }
      })
      .catch(() => {})
    const modes: AgentMode[] = ['ask', 'plan', 'agent']
    void getSettings([
      SETTING_KEYS.model,
      SETTING_KEYS.reasoningEffort,
      ...modes.flatMap((mode) => {
        const keys = MODE_SETTING_KEYS[mode]
        return [keys.model, keys.effort]
      })
    ])
      .then((settings) => {
        if (cancelled) {
          return
        }
        const [model, effort, ...modeSettings] = settings
        if (model?.value) {
          setFallbackModelId(model.value)
        }
        setFallbackEffort(effort?.value ?? null)
        const entries = modes.map((mode, index) => {
          const modelSetting = modeSettings[index * 2]
          const effortSetting = modeSettings[index * 2 + 1]
          return [
            mode,
            { model: modelSetting?.value ?? null, effort: effortSetting?.value ?? null }
          ] as const
        })
        setModeDefaults(Object.fromEntries(entries) as Record<AgentMode, ModeDefault>)
      })
      .catch(() => {})
    if (isTauri()) {
      let unlisten: (() => void) | undefined
      void listen<string>('approval-notice-open', (event) => {
        if (event.payload) {
          navigate(`/sessions/${event.payload}`)
          void chat.selectSession(event.payload)
        }
      }).then((stop) => {
        unlisten = stop
      })
      onCleanup(() => unlisten?.())
    }
    onCleanup(() => {
      cancelled = true
    })
  })

  let previousWorkspace: string | null | undefined = undefined
  createEffect(() => {
    if (!workspaces.loaded) {
      return
    }
    const switched =
      previousWorkspace !== undefined && previousWorkspace !== workspaces.activeWorkspaceId
    previousWorkspace = workspaces.activeWorkspaceId
    // The load reads the session list. Tracked, that read would reload the list
    // every time a session was added or removed.
    untrack(() => void chat.loadSessions(switched ? { draft: true } : undefined))
  })

  createEffect(() => {
    if (workspaces.loaded && workspaces.workspaces.length === 0) {
      navigate('/workspaces', { replace: true })
    }
  })

  const chatSessionId = () => /^\/sessions\/([^/]+)$/.exec(location.pathname)?.[1] ?? null

  createEffect(() => {
    const id = chatSessionId()
    if (isRouting() || chat.loading || !id) {
      return
    }
    // A session being deleted is not opened again: the route still names it
    // for a moment after the chat has moved off it.
    if (!chat.sessions.some((session) => session.id === id && !session.deleting)) {
      return
    }
    if (chat.activeSessionId !== id || chat.draftSelected) {
      void chat.selectSession(id)
    }
  })

  const activeSession = createMemo(() =>
    !chat.draftSelected && chat.activeSessionId
      ? (chat.sessions.find((session) => session.id === chat.activeSessionId) ?? null)
      : null
  )
  const sessionTitle = createMemo(() => {
    if (chat.loading && !activeSession() && !chat.draftSelected) {
      return 'Loading…'
    }
    return sessionDisplayTitle(activeSession())
  })
  const runningIds = createMemo(() =>
    chat.sessions
      .filter((session) => sessionMark(session, chat.phaseBySession[session.id]) === 'running')
      .map((session) => session.id)
  )
  const phase = createMemo((): AgentPhase => {
    if (chat.draftSelected || !chat.activeSessionId) {
      return 'idle'
    }
    return chat.phaseBySession[chat.activeSessionId!] ?? 'idle'
  })
  const messages = createMemo(() =>
    chat.activeSessionId && !chat.draftSelected
      ? (chat.messagesBySession[chat.activeSessionId!] ?? [])
      : []
  )
  const echo = createMemo(() =>
    chat.activeSessionId &&
    !chat.draftSelected &&
    chat.pendingEcho?.sessionId === chat.activeSessionId
      ? chat.pendingEcho!.text
      : null
  )
  const echoFiles = createMemo(() =>
    chat.activeSessionId &&
    !chat.draftSelected &&
    chat.pendingEcho?.sessionId === chat.activeSessionId
      ? chat.pendingEcho!.files
      : []
  )
  const turnError = createMemo(() => {
    if (chat.draftSelected || !chat.activeSessionId) {
      return null
    }
    return chat.turnErrorBySession[chat.activeSessionId] ?? null
  })
  const mode = createMemo((): AgentMode =>
    chat.draftSelected || !activeSession() ? chat.draftMode : sessionMode(activeSession())
  )
  const defaultModelId = () => modeDefaults()[mode()].model ?? fallbackModelId()
  const defaultEffort = () => modeDefaults()[mode()].effort ?? fallbackEffort()
  const modelId = () =>
    chat.draftSelected || !activeSession() ? chat.draftModel : sessionModel(activeSession(), mode())
  const effort = () =>
    chat.draftSelected || !activeSession()
      ? chat.draftEffort
      : sessionEffort(activeSession(), mode())
  const agentRunning = () => phase() !== 'idle'
  const deleting = () => Boolean(activeSession()?.deleting)
  const removingTree = () => activeSession()?.worktree?.state === 'removing'
  const composerDraftKey = () =>
    chat.draftSelected || !chat.activeSessionId ? DRAFT_BUSY : chat.activeSessionId!
  // Only a request for the chat on screen makes its composer wait.
  const composerPending = () => chat.busy || Boolean(chat.busyBySession[composerDraftKey()])
  const composerLocked = () =>
    chat.loading || composerPending() || stopping() || deleting() || removingTree()
  const sessionBusy = (id: string) => Boolean(chat.busyBySession[id])
  const stopping = () =>
    !chat.draftSelected &&
    chat.activeSessionId !== null &&
    chat.stoppingSessionId === chat.activeSessionId
  const fresh = () => messages().length === 0 && echo() === null
  // A chat has no row yet, so the greeting's draft choices are still in play.
  const drafting = () => chat.draftSelected || !activeSession()
  const sandboxLocked = () => drafting() && sandboxNeedsWorktree(chat.draftSandbox)
  // Why Send is off for this draft. MicroVM cannot run anywhere but its own
  // tree, so a draft that asks for one without the other cannot be sent.
  const blockedReason = () => {
    if (!drafting()) {
      return null
    }
    return draftBlockedReason({
      choice: chat.draftSandbox,
      worktree: chat.draftWorktree,
      worktreesEnabled: Boolean(worktrees.list?.enabled)
    })
  }
  const renameTarget = () => chat.sessions.find((session) => session.id === renameId()) ?? null
  const deleteTarget = () => chat.sessions.find((session) => session.id === deleteId()) ?? null

  const openSession = (id: string) => {
    // Navigate first: the route reaches `location` on a later microtask, so the
    // reconciling effect below must see `isRouting()` already true and bail.
    // Writing the store first would let that effect re-select the old route.
    if (location.pathname !== `/sessions/${id}`) {
      navigate(`/sessions/${id}`)
    }
    void chat.selectSession(id)
  }
  const openDraft = () => {
    // See openSession: navigate before the store write so the reconciling effect
    // does not read a stale `/sessions/:id` route and undo the draft selection.
    if (location.pathname !== '/') {
      navigate('/')
    }
    chat.selectDraft()
  }

  // Where a new chat runs, between the greeting and the composer. Only while
  // the chat has no row: these are stored at create (the sandbox at the latest
  // on the first sandboxed command) and cannot change afterwards.
  const newChatOptions = () => ({
    disabled: composerLocked(),
    sandbox: {
      workspaceId: workspaces.activeWorkspaceId,
      value: chat.draftSandbox,
      onSelect: (choice: SandboxChoice) => chat.setDraftSandbox(choice)
    },
    worktree: worktrees.list?.enabled
      ? {
          on: chat.draftWorktree,
          onToggle: (on: boolean) => chat.setDraftWorktree(on),
          branch: chat.draftBranch,
          onBranchInput: (name: string) => chat.setDraftBranch(name),
          // MicroVM needs the tree, so the switch is on and stays on while it is
          // the chosen sandbox.
          locked: sandboxLocked(),
          lockedReason: 'MicroVM needs its own worktree, so this chat keeps one'
        }
      : undefined
  })

  const chatProps = () => ({
    messages: messages(),
    sessionId: chat.activeSessionId,
    echo: echo(),
    echoFiles: echoFiles(),
    phase: phase(),
    mode: mode(),
    deciding: composerPending(),
    onDecide: (callId: string, decision: 'approve' | 'reject') => {
      const id = chat.activeSessionId
      if (id) {
        void chat.decideCall(id, callId, decision)
      }
    },
    disabled: composerLocked(),
    pending: composerPending(),
    running: agentRunning(),
    stopping: stopping(),
    onStop: () => void chat.stopAgent(),
    onSubmit: chat.sendInstruction,
    models: models(),
    modelId: modelId(),
    effort: effort(),
    defaultModelId: defaultModelId(),
    defaultEffort: defaultEffort(),
    onModeChange: (next: AgentMode) => void chat.setModeChoice(next),
    blocked: blockedReason(),
    onModelChange: (model: string | null) => void chat.setModelChoice(model),
    onEffortChange: (next: string | null) => void chat.setEffortChoice(next),
    draftKey: composerDraftKey(),
    error: turnError(),
    pendingText: echo(),
    workspaceId: workspaces.activeWorkspaceId,
    onCompact: () => void chat.compactAgent(),
    compacting: chat.compactingSessionId === chat.activeSessionId,
    worktree: activeSession()?.worktree ?? null,
    onWorktreeDecided: (id: string) => void chat.refreshSession(id)
  })

  return (
    <div class={styles.shell}>
      <SidebarStrip />
      <Show when={!sidebar.collapsed}>
        <Sidebar
          sessions={chat.sessions}
          activeSessionId={chat.draftSelected ? '' : (activeSession()?.id ?? '')}
          draftSelected={chat.draftSelected}
          phaseBySession={chat.phaseBySession}
          disabled={chat.loading}
          onSelectSession={openSession}
          onNewSession={openDraft}
          onRenameSession={(id) => {
            setRenameError(null)
            setRenameId(id)
          }}
          onDeleteSession={(id) => {
            setDeleteError(null)
            setDeleteId(id)
          }}
        />
      </Show>
      <div class={styles.main}>
        <TopBar
          sessionTitle={sessionTitle()}
          collapsed={sidebar.collapsed}
          worktree={activeSession()?.worktree ?? null}
          sessionId={activeSession()?.id ?? null}
          onWorktreeChanged={(id) => void chat.refreshSession(id)}
          sandbox={
            activeSession()?.sandbox
              ? {
                  mechanism: activeSession()?.sandbox?.mechanism ?? null,
                  source: activeSession()!.sandbox!.source
                }
              : null
          }
        />
        <ErrorNotices />
        <Show when={deleting() && activeSession()}>
          {(session) => (
            <div class={styles.loadingTranscript} role="status">
              <span class={styles.spinner} aria-hidden="true" />
              This chat is being deleted. {cleanupText(session().id, 'delete')}
            </div>
          )}
        </Show>
        <Show when={chat.transcriptLoading && messages().length === 0 && echo() === null}>
          <div class={styles.loadingTranscript} role="status">
            <span class={styles.spinner} aria-hidden="true" />
            Loading conversation
          </div>
        </Show>
        <Show
          when={!(chat.transcriptLoading && messages().length === 0 && echo() === null) && fresh()}
        >
          <div class={styles.welcome}>
            <EmptyGreeting />
            {/* A child of the welcome stack, not the composer's column, so the
                stack's one gap puts equal space above and below it. */}
            <NewChatOptions {...newChatOptions()} />
            <div class={styles.welcomeColumn}>
              <Composer placement="welcome" {...chatProps()} />
              <Show when={chat.draftSelected && chat.draftError}>
                {(message) => (
                  <div class={styles.welcomeError} role="alert">
                    {message()}
                    <ManageWorktreesButton error={message()} />
                  </div>
                )}
              </Show>
            </div>
          </div>
        </Show>
        <Show
          when={!(chat.transcriptLoading && messages().length === 0 && echo() === null) && !fresh()}
        >
          <ChatPanel {...chatProps()} />
        </Show>
      </div>
      <WorktreesDialog
        onOpenSession={openSession}
        onRemoved={(id) => void chat.refreshSession(id)}
      />
      <MergeDialog onChanged={(id) => void chat.refreshSession(id)} />
      <FilePreview />
      <Show when={renameTarget()}>
        {(target) => (
          <RenameSessionDialog
            open
            initialTitle={target().title ?? ''}
            busy={sessionBusy(target().id)}
            error={renameError()}
            onCancel={() => {
              setRenameError(null)
              setRenameId(null)
            }}
            onSave={(title) => {
              void chat.renameSession(target().id, title).then(() => {
                const message = chat.error
                if (message) {
                  setRenameError(message)
                  return
                }
                setRenameId(null)
              })
            }}
          />
        )}
      </Show>
      <Show when={deleteTarget()}>
        {(target) => (
          <DeleteSessionDialog
            open
            title={sessionDisplayTitle(target())}
            sessionId={target().id}
            worktree={target().worktree}
            running={runningIds().includes(target().id)}
            busy={sessionBusy(target().id)}
            error={deleteError()}
            onCancel={() => {
              setDeleteError(null)
              setDeleteId(null)
            }}
            onDelete={() => {
              clearCleanupStep(target().id)
              void chat.removeSession(target().id).then(() => {
                const message = chat.error
                if (message) {
                  setDeleteError(message)
                  return
                }
                setDeleteId(null)
              })
            }}
          />
        )}
      </Show>
    </div>
  )
}

function sessionModel(session: ChatSession | null, mode: AgentMode): string | null {
  return session?.model_config[mode]?.model ?? null
}

function sessionEffort(session: ChatSession | null, mode: AgentMode): string | null {
  return session?.model_config[mode]?.reasoning_effort ?? null
}
