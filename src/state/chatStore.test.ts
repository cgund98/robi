import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('../api/messages', () => ({
  listMessages: vi.fn(async () => []),
  decideToolCall: vi.fn(async () => {}),
  stopSession: vi.fn(async () => {}),
  submitInstruction: vi.fn(async () => 'accepted' as const),
  getMessage: vi.fn(),
  getToolOriginal: vi.fn(),
  imageUrl: (sessionId: string, imageId: string) =>
    `/api/v1/chat_sessions/${sessionId}/images/${imageId}`
}))

vi.mock('../api/sessions', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../api/sessions')>()
  return {
    ...actual,
    listSessions: vi.fn(async () => []),
    createSession: vi.fn(),
    deleteSession: vi.fn(async () => undefined),
    getSession: vi.fn(async (id: string) => ({
      id,
      workspace_id: 'w',
      title: null,
      path_allow_read: [],
      path_allow_write: [],
      path_deny_read: [],
      path_deny_write: [],
      allow_hosts: [],
      mode: 'agent',
      model_config: {},
      created_at: '',
      updated_at: '',
      last_used_at: '',
      has_pending_agent: false,
      turn_display: 'idle'
    }))
  }
})

import {
  decideToolCall,
  getMessage,
  listMessages,
  stopSession,
  submitInstruction
} from '../api/messages'
import { ApiError, createSession, deleteSession, getSession, listSessions } from '../api/sessions'
import type { ChatSession } from '../api/sessions'
import { chat, FAILED_TURN_TEXT, patchChat } from './chatStore'
import { errors } from './errorLog'
import { patchWorkspaces } from './workspaceStore'

function row(id: string, turnDisplay: string): ChatSession {
  return {
    id,
    workspace_id: 'w',
    title: null,
    path_allow_read: [],
    path_allow_write: [],
    path_deny_read: [],
    path_deny_write: [],
    allow_hosts: [],
    mode: 'agent',
    model_config: {},
    created_at: '',
    updated_at: '',
    last_used_at: '',
    has_pending_agent: false,
    turn_display: turnDisplay,
    sandbox: { mechanism: null, source: 'default' },
    deleting: false
  }
}

describe('decideCall', () => {
  afterEach(() => {
    patchChat({
      busy: false,
      error: null,
      sessions: [],
      messagesBySession: {},
      phaseBySession: {}
    })
    vi.mocked(decideToolCall).mockReset()
    vi.mocked(getMessage).mockReset()
  })

  it('reloads the message when the decision fails and keeps the bar if the call is still open', async () => {
    vi.mocked(decideToolCall).mockRejectedValueOnce(new Error('chat session is running'))
    vi.mocked(getMessage).mockResolvedValueOnce({
      id: 'm1',
      role: 'assistant',
      text: '',
      tool_calls: [
        {
          id: 'c1',
          name: 'shell',
          arguments: {},
          approval_status: 'pending',
          execution_status: 'not_started'
        }
      ]
    } as never)
    patchChat({
      sessions: [{ id: 's1', has_pending_agent: false } as never],
      messagesBySession: {
        s1: [
          {
            id: 'm1',
            role: 'assistant',
            text: '',
            tool_calls: [
              {
                id: 'c1',
                name: 'shell',
                arguments: {},
                approval_status: 'pending',
                execution_status: 'not_started'
              }
            ]
          } as never
        ]
      }
    })

    await chat.decideCall('s1', 'c1', 'approve')

    expect(getMessage).toHaveBeenCalledWith('s1', 'm1')
    expect(chat.phaseBySession.s1).toBe('idle')
    expect(chat.error).toBe('chat session is running')
    expect(chat.sessions[0]?.has_pending_agent).toBe(false)
  })

  it('keeps thinking when the reloaded call is no longer waiting', async () => {
    vi.mocked(decideToolCall).mockRejectedValueOnce(new Error('chat session is running'))
    vi.mocked(getMessage).mockResolvedValueOnce({
      id: 'm1',
      role: 'assistant',
      text: '',
      tool_calls: [
        {
          id: 'c1',
          name: 'shell',
          arguments: {},
          approval_status: 'approved',
          execution_status: 'running'
        }
      ]
    } as never)
    patchChat({
      messagesBySession: {
        s1: [
          {
            id: 'm1',
            role: 'assistant',
            text: '',
            tool_calls: [
              {
                id: 'c1',
                name: 'shell',
                arguments: {},
                approval_status: 'pending',
                execution_status: 'not_started'
              }
            ]
          } as never
        ]
      }
    })

    await chat.decideCall('s1', 'c1', 'reject')

    expect(chat.phaseBySession.s1).toBe('thinking')
    expect(chat.error).toBeNull()
    expect(chat.messagesBySession.s1?.[0]?.tool_calls[0]?.approval_status).toBe('approved')
  })
})

describe('selectSession', () => {
  afterEach(() => {
    patchChat({
      activeSessionId: null,
      draftSelected: false,
      messagesBySession: {},
      reviewTickBySession: {}
    })
  })

  it('reloads the review so the strip reflects the opened session', async () => {
    await chat.selectSession('s1')

    expect(chat.activeSessionId).toBe('s1')
    expect(chat.reviewTickBySession.s1).toBe(1)
  })

  it('does not reload the review when the session is already open', async () => {
    await chat.selectSession('s1')
    await chat.selectSession('s1')

    expect(chat.reviewTickBySession.s1).toBe(1)
  })
})

describe('turn errors', () => {
  afterEach(() => {
    patchChat({
      activeSessionId: null,
      draftSelected: false,
      turnErrorBySession: {},
      phaseBySession: {},
      busy: false
    })
  })

  it('keeps a failed turn under its session and clears it when the next instruction goes out', async () => {
    await chat.finishTurn('s1', 'provider error: the credential was refused')
    expect(chat.turnErrorBySession.s1).toBe('provider error: the credential was refused')

    patchChat({ activeSessionId: 's1' })
    expect(await chat.sendInstruction('try again')).toBe(true)
    expect(chat.turnErrorBySession.s1).toBeUndefined()
  })
})

describe('failed-turn banner from the session row', () => {
  afterEach(() => {
    patchChat({
      activeSessionId: null,
      draftSelected: false,
      sessions: [],
      turnErrorBySession: {},
      phaseBySession: {},
      busy: false
    })
    vi.mocked(getSession).mockReset()
  })

  it('shows the banner for a failed row whose frame was missed', async () => {
    patchChat({ sessions: [row('s1', 'idle')] })
    vi.mocked(getSession).mockResolvedValueOnce(row('s1', 'failed'))

    await chat.refreshSession('s1')

    expect(chat.turnErrorBySession.s1).toBe(FAILED_TURN_TEXT)
  })

  it('keeps the message the frame gave', async () => {
    patchChat({ sessions: [row('s1', 'idle')], turnErrorBySession: { s1: 'rate limited' } })

    chat.noteTurnDisplay('s1', 'failed')

    expect(chat.turnErrorBySession.s1).toBe('rate limited')
  })

  it('hides the banner when a newer turn is pending', () => {
    patchChat({ sessions: [row('s1', 'failed')], turnErrorBySession: { s1: 'rate limited' } })

    chat.noteTurnDisplay('s1', 'pending')

    expect(chat.turnErrorBySession.s1).toBeUndefined()
  })

  it('does not bring the banner back from a read that started before the send', async () => {
    patchChat({ activeSessionId: 's1', sessions: [row('s1', 'failed')] })
    let answer: (session: ChatSession) => void = () => {}
    vi.mocked(getSession).mockImplementationOnce(
      () => new Promise<ChatSession>((resolve) => (answer = resolve))
    )
    const refresh = chat.refreshSession('s1')

    expect(await chat.sendInstruction('try again')).toBe(true)
    answer(row('s1', 'failed'))
    await refresh

    expect(chat.turnErrorBySession.s1).toBeUndefined()
  })
})

describe('stop while a send is out', () => {
  afterEach(() => {
    patchChat({
      activeSessionId: null,
      draftSelected: false,
      sessions: [],
      phaseBySession: {},
      stoppingSessionId: null,
      busy: false
    })
    vi.mocked(stopSession).mockReset()
    vi.mocked(submitInstruction).mockReset()
  })

  function holdStop(): () => void {
    let finish: () => void = () => {}
    vi.mocked(stopSession).mockImplementationOnce(
      () => new Promise<void>((resolve) => (finish = resolve))
    )
    return () => finish()
  }

  it('makes Stop usable again when a send made during the stop is accepted', async () => {
    patchChat({
      activeSessionId: 's1',
      sessions: [row('s1', 'pending')],
      phaseBySession: { s1: 'thinking' }
    })
    const finish = holdStop()
    const stop = chat.stopAgent()
    expect(chat.stoppingSessionId).toBe('s1')

    expect(await chat.sendInstruction('actually, do this')).toBe(true)

    expect(chat.stoppingSessionId).toBeNull()
    finish()
    await stop
  })

  it('makes Stop usable again when a turn starts during the stop', async () => {
    patchChat({
      activeSessionId: 's1',
      sessions: [row('s1', 'pending')],
      phaseBySession: { s1: 'thinking' }
    })
    const finish = holdStop()
    const stop = chat.stopAgent()

    chat.setPhase('s1', 'thinking')

    expect(chat.stoppingSessionId).toBeNull()
    finish()
    await stop
  })
})

describe('stream reconnects', () => {
  afterEach(() => {
    patchChat({ activeSessionId: null, draftSelected: false, sessions: [], messagesBySession: {} })
    patchWorkspaces({ activeWorkspaceId: null })
    vi.mocked(listMessages).mockReset()
    vi.mocked(listSessions).mockReset()
  })

  it('keeps the newer reconnect transcript when the older one returns last', async () => {
    patchWorkspaces({ activeWorkspaceId: 'w' })
    patchChat({ activeSessionId: 's1', sessions: [row('s1', 'pending')] })
    vi.mocked(listSessions).mockResolvedValue([row('s1', 'awaiting_approval')])
    let answerOlder: (messages: never[]) => void = () => {}
    vi.mocked(listMessages)
      .mockImplementationOnce(() => new Promise((resolve) => (answerOlder = resolve)))
      .mockResolvedValueOnce([{ id: 'newer' }] as never[])

    const older = chat.hydrateFromStream()
    await vi.waitFor(() => expect(listMessages).toHaveBeenCalledTimes(1))
    // A frame between the drops stamps the session, so the second reconnect
    // starts its own read instead of joining the first.
    chat.noteTurnDisplay('s1', 'awaiting_approval')
    await chat.hydrateFromStream()
    expect(chat.messagesBySession.s1?.map((message) => message.id)).toEqual(['newer'])

    answerOlder([])
    await older

    expect(chat.messagesBySession.s1?.map((message) => message.id)).toEqual(['newer'])
  })
})

describe('a send held for the worktree', () => {
  beforeEach(() => {
    patchChat({
      activeSessionId: 's1',
      draftSelected: false,
      sessions: [row('s1', 'idle')],
      phaseBySession: {},
      busy: false,
      pendingEcho: null
    })
    vi.mocked(submitInstruction).mockReset()
  })

  it('shows the stored message and starts no turn', async () => {
    vi.mocked(submitInstruction).mockResolvedValueOnce('held')
    vi.mocked(listMessages).mockResolvedValueOnce([
      { id: 'm1', role: 'user', content: 'fix the login form' }
    ] as never[])

    expect(await chat.sendInstruction('fix the login form')).toBe(true)

    expect(chat.busy).toBe(false)
    expect(chat.phaseBySession.s1 ?? 'idle').toBe('idle')
    expect(chat.messagesBySession.s1?.map((message) => message.content)).toEqual([
      'fix the login form'
    ])
    expect(chat.pendingEcho).toBeNull()
  })
})

describe('a worktree change on the session row', () => {
  it('replaces the row even when nothing else changed', async () => {
    patchChat({ activeSessionId: 's1', draftSelected: false, sessions: [row('s1', 'idle')] })
    vi.mocked(getSession).mockResolvedValueOnce({
      ...row('s1', 'idle'),
      worktree: {
        path: '/work/app/.robi/worktrees/s1',
        branch: 'robi/s1',
        base: '0'.repeat(40),
        base_ref: 'HEAD',
        state: 'awaiting_setup'
      }
    } as ChatSession)

    await chat.refreshSession('s1')

    expect(chat.sessions[0].worktree?.state).toBe('awaiting_setup')
  })
})

describe('a first send the server refuses', () => {
  it('takes the empty chat back and shows the reason on the greeting', async () => {
    patchWorkspaces({ activeWorkspaceId: 'w' })
    patchChat({
      activeSessionId: null,
      draftSelected: true,
      sessions: [],
      busy: false,
      draftMode: 'plan',
      draftError: null
    })
    vi.mocked(createSession).mockResolvedValueOnce(row('s-new', 'idle'))
    vi.mocked(submitInstruction).mockRejectedValueOnce(
      new ApiError(409, 'this workspace already has 8 worktrees')
    )

    expect(await chat.sendInstruction('hello')).toBe(false)

    expect(deleteSession).toHaveBeenCalledWith('s-new')
    expect(chat.sessions.map((session) => session.id)).not.toContain('s-new')
    expect(chat.draftSelected).toBe(true)
    expect(chat.activeSessionId).toBeNull()
    expect(chat.draftMode).toBe('plan')
    expect(chat.draftError).toContain('8 worktrees')
    const logged = errors.entries.find((entry) => entry.message.includes('8 worktrees'))
    expect(logged?.open).toBe(false)
  })
})

describe('a first send from the greeting', () => {
  beforeEach(() => {
    patchWorkspaces({ activeWorkspaceId: 'w' })
    patchChat({
      activeSessionId: null,
      draftSelected: true,
      sessions: [row('s0', 'idle')],
      busy: false,
      draftError: null,
      // A fresh draft: a test that leaves MicroVM chosen without a tree would
      // otherwise block every send after it.
      draftSandbox: 'default',
      draftWorktree: false,
      draftBranch: '',
      phaseBySession: {},
      pendingEcho: null
    })
    vi.mocked(submitInstruction).mockReset()
  })

  it('sends the remembered switch as it stands', async () => {
    vi.mocked(createSession).mockReset()
    vi.mocked(submitInstruction).mockResolvedValue('accepted')

    chat.setDraftWorktree(false)
    expect(JSON.parse(localStorage.getItem('robi.newChat.w')!)).toMatchObject({ worktree: false })
    vi.mocked(createSession).mockResolvedValueOnce(row('s-off', 'idle'))
    await chat.sendInstruction('in the root')
    expect(vi.mocked(createSession).mock.calls[0][2]).toMatchObject({ worktree: false })
    // The next new chat keeps the choice.
    chat.selectDraft()
    expect(chat.draftWorktree).toBe(false)

    chat.setDraftWorktree(true)
    expect(JSON.parse(localStorage.getItem('robi.newChat.w')!)).toMatchObject({ worktree: true })
    patchChat({ activeSessionId: null, draftSelected: true, busy: false })
    vi.mocked(createSession).mockResolvedValueOnce(row('s-on', 'idle'))
    await chat.sendInstruction('in a tree')
    expect(vi.mocked(createSession).mock.calls[1][2]).toMatchObject({ worktree: true })
  })

  it('sends a typed branch only with the worktree on, and clears it after create', async () => {
    vi.mocked(createSession).mockReset()
    vi.mocked(submitInstruction).mockResolvedValue('accepted')

    chat.setDraftWorktree(false)
    chat.setDraftBranch('ENG-123')
    vi.mocked(createSession).mockResolvedValueOnce(row('s-root', 'idle'))
    await chat.sendInstruction('in the root')
    expect(vi.mocked(createSession).mock.calls[0][2]).not.toHaveProperty('branch')

    patchChat({ activeSessionId: null, draftSelected: true, busy: false })
    chat.setDraftWorktree(true)
    chat.setDraftBranch('  ENG-124  ')
    vi.mocked(createSession).mockResolvedValueOnce(row('s-branch', 'idle'))
    await chat.sendInstruction('on a named branch')
    expect(vi.mocked(createSession).mock.calls[1][2]).toMatchObject({
      worktree: true,
      branch: 'ENG-124'
    })
    // A branch belongs to one chat; the next one starts unnamed.
    expect(chat.draftBranch).toBe('')
  })

  it('keeps the typed branch when the create is refused', async () => {
    vi.mocked(createSession).mockReset()
    patchChat({ activeSessionId: null, draftSelected: true, busy: false, draftError: null })
    chat.setDraftWorktree(true)
    chat.setDraftBranch('eng-1')
    vi.mocked(createSession).mockRejectedValueOnce(
      new Error('`eng-1` does not match `ENG-\\d+`, from the worktree_branch_pattern setting')
    )
    expect(await chat.sendInstruction('hello')).toBe(false)
    expect(chat.draftBranch).toBe('eng-1')
    expect(chat.draftError).toContain('does not match')
  })

  it('turns the worktree on when MicroVM is chosen and leaves it there', () => {
    chat.setDraftWorktree(false)
    chat.setDraftSandbox('container')
    expect(chat.draftWorktree).toBe(false)

    // MicroVM cannot run in the workspace root, so choosing it forces the tree.
    chat.setDraftSandbox('microvm')
    expect(chat.draftWorktree).toBe(true)
    expect(JSON.parse(localStorage.getItem('robi.newChat.w')!)).toEqual({
      worktree: true,
      sandbox: 'microvm'
    })

    // Turning the toggle off by hand is the composer's job to prevent; the store
    // still holds whatever it is told, so the guard below is what saves a send.
    chat.setDraftWorktree(false)
    expect(chat.draftWorktree).toBe(false)
  })

  it('refuses to create a MicroVM chat with no worktree', async () => {
    vi.mocked(createSession).mockReset()
    vi.mocked(submitInstruction).mockReset()
    patchChat({ activeSessionId: null, draftSelected: true, busy: false, draftError: null })

    chat.setDraftSandbox('microvm')
    // The state the composer blocks; reached here directly to check the backstop.
    chat.setDraftWorktree(false)
    expect(await chat.sendInstruction('hello')).toBe(false)
    expect(createSession).not.toHaveBeenCalled()
    expect(chat.draftError).toContain('MicroVM needs its own worktree')
  })

  it('sends the sandbox choice and keeps it for the next chat in the workspace', async () => {
    vi.mocked(createSession).mockReset()
    vi.mocked(submitInstruction).mockResolvedValue('accepted')
    localStorage.removeItem('robi.newChat.w')

    // Nothing remembered: a new chat starts on Default.
    patchChat({ draftSelected: false })
    chat.selectDraft()
    expect(chat.draftSandbox).toBe('default')
    vi.mocked(createSession).mockResolvedValueOnce(row('s-default', 'idle'))
    await chat.sendInstruction('hello')
    expect(vi.mocked(createSession).mock.calls[0][2]).toMatchObject({
      sandboxMechanism: 'default'
    })

    chat.setDraftSandbox('microvm')
    expect(chat.draftSandbox).toBe('microvm')
    patchChat({ activeSessionId: null, draftSelected: true, busy: false })
    vi.mocked(createSession).mockResolvedValueOnce(row('s-microvm', 'idle'))
    await chat.sendInstruction('in a vm')
    expect(vi.mocked(createSession).mock.calls[1][2]).toMatchObject({
      sandboxMechanism: 'microvm',
      // MicroVM needs its own tree, and choosing it turned the switch on.
      worktree: true
    })

    // Back to the greeting: the workspace remembers where its last chat ran.
    patchChat({ draftSelected: false, draftSandbox: 'default' })
    chat.selectDraft()
    expect(chat.draftSandbox).toBe('microvm')
    expect(JSON.parse(localStorage.getItem('robi.newChat.w')!)).toEqual({
      worktree: true,
      sandbox: 'microvm'
    })
  })

  it('keeps the choices per workspace and never the branch', async () => {
    localStorage.removeItem('robi.newChat.w')
    localStorage.removeItem('robi.newChat.w2')
    chat.setDraftSandbox('container')
    chat.setDraftWorktree(true)
    chat.setDraftBranch('ENG-9')
    expect(localStorage.getItem('robi.newChat.w')).not.toContain('ENG-9')

    // Another workspace starts from its own, empty, record.
    patchWorkspaces({ activeWorkspaceId: 'w2' })
    await chat.loadSessions({ draft: true })
    expect(chat.draftSandbox).toBe('default')
    expect(chat.draftWorktree).toBe(false)
    expect(chat.draftBranch).toBe('')

    // And back: the first workspace's choices return, the branch does not.
    patchWorkspaces({ activeWorkspaceId: 'w' })
    await chat.loadSessions({ draft: true })
    expect(chat.draftSandbox).toBe('container')
    expect(chat.draftWorktree).toBe(true)
    expect(chat.draftBranch).toBe('')
  })

  it('stays on the greeting until the server takes the message', async () => {
    vi.mocked(createSession).mockResolvedValueOnce(row('s-new', 'idle'))
    let answer: (status: 'accepted') => void = () => {}
    vi.mocked(submitInstruction).mockImplementationOnce(
      () => new Promise((resolve) => (answer = resolve))
    )

    const sending = chat.sendInstruction('hello')
    await vi.waitFor(() => expect(submitInstruction).toHaveBeenCalled())
    expect(chat.draftSelected).toBe(true)
    expect(chat.activeSessionId).toBeNull()
    expect(chat.busyBySession).toEqual({ draft: true })

    answer('accepted')
    expect(await sending).toBe(true)
    expect(chat.draftSelected).toBe(false)
    expect(chat.activeSessionId).toBe('s-new')
    expect(chat.busy).toBe(false)
  })

  it('leaves the reader in a chat they opened while it was sent', async () => {
    vi.mocked(createSession).mockResolvedValueOnce(row('s-new', 'idle'))
    let answer: (status: 'accepted') => void = () => {}
    vi.mocked(submitInstruction).mockImplementationOnce(
      () => new Promise((resolve) => (answer = resolve))
    )

    const sending = chat.sendInstruction('hello')
    await vi.waitFor(() => expect(submitInstruction).toHaveBeenCalled())
    await chat.selectSession('s0')
    answer('accepted')
    expect(await sending).toBe(true)

    expect(chat.activeSessionId).toBe('s0')
    expect(chat.sessions.map((session) => session.id)).toContain('s-new')
  })
})

describe('removeSession', () => {
  beforeEach(() => {
    patchChat({
      sessions: [row('s1', 'idle'), row('s2', 'idle')],
      activeSessionId: 's1',
      draftSelected: false,
      error: null,
      busy: false,
      busyBySession: {}
    })
  })

  afterEach(() => {
    patchChat({ sessions: [], activeSessionId: null, draftSelected: false, error: null })
  })

  it('keeps the row as deleting and moves the chat off it until the event arrives', async () => {
    await chat.removeSession('s1')

    expect(deleteSession).toHaveBeenCalledWith('s1')
    expect(chat.sessions.map((session) => [session.id, session.deleting])).toEqual([
      ['s1', true],
      ['s2', false]
    ])
    expect(chat.activeSessionId).toBe('s2')
    expect(chat.busy).toBe(false)

    await chat.forgetSession('s1')

    expect(chat.sessions.map((session) => session.id)).toEqual(['s2'])
    expect(chat.activeSessionId).toBe('s2')
  })

  it('holds only the session being deleted while the request is out', async () => {
    let answer: () => void = () => {}
    vi.mocked(deleteSession).mockImplementationOnce(
      () => new Promise<void>((resolve) => (answer = resolve))
    )
    vi.mocked(submitInstruction).mockClear()

    const removing = chat.removeSession('s2')

    expect(chat.busyBySession).toEqual({ s2: true })
    expect(chat.busy).toBe(false)
    expect(await chat.sendInstruction('still works')).toBe(true)
    expect(submitInstruction).toHaveBeenCalledWith('s1', 'still works', undefined, undefined)

    answer()
    await removing

    expect(chat.busyBySession).toEqual({})
  })

  it('goes to the new-chat page when every other session is being deleted', async () => {
    patchChat({ sessions: [row('s1', 'idle'), { ...row('s2', 'idle'), deleting: true }] })

    await chat.removeSession('s1')

    expect(chat.draftSelected).toBe(true)
    expect(chat.activeSessionId).toBeNull()
  })

  it('leaves the session alone when the server refuses', async () => {
    vi.mocked(deleteSession).mockRejectedValueOnce(new Error('open in another process'))

    await chat.removeSession('s1')

    expect(chat.sessions[0]?.deleting).toBe(false)
    expect(chat.activeSessionId).toBe('s1')
    expect(chat.error).toBe('open in another process')
  })
})

describe('a session list reload that is overtaken', () => {
  beforeEach(() => {
    patchWorkspaces({ activeWorkspaceId: 'w' })
    patchChat({
      sessions: [row('s1', 'idle'), row('s2', 'idle')],
      activeSessionId: 's1',
      draftSelected: false,
      busy: false,
      loading: false,
      busyBySession: {}
    })
  })

  afterEach(() => {
    patchChat({ sessions: [], activeSessionId: null, draftSelected: false, error: null })
  })

  async function overtake(by: () => Promise<void> | void) {
    let answer: (sessions: ChatSession[]) => void = () => {}
    vi.mocked(listSessions).mockImplementationOnce(
      () => new Promise((resolve) => (answer = resolve))
    )
    const loading = chat.loadSessions()
    expect(chat.busy).toBe(true)
    await by()
    answer([row('s1', 'idle'), row('s2', 'idle')])
    await loading
  }

  it('does not leave the composer locked when another session is forgotten', async () => {
    await overtake(() => chat.forgetSession('s2'))

    expect(chat.busy).toBe(false)
    expect(chat.sessions.map((session) => session.id)).toEqual(['s1'])
  })

  it('does not leave the composer locked when another session is opened', async () => {
    await overtake(() => chat.selectSession('s2'))

    expect(chat.busy).toBe(false)
  })
})
