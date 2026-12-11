import { MemoryRouter, Route, createMemoryHistory } from '@solidjs/router'
import { render } from 'solid-js/web'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { ChatSession } from '../../api/sessions'
import { Sidebar } from './Sidebar'
import { patchWorkspaces } from '../../state/workspaceStore'
import { patchWorktrees, worktrees } from '../../state/worktreeStore'
import type { WorktreeList } from '../../api/worktrees'

function worktreeList(patch: Partial<WorktreeList> = {}): WorktreeList {
  return {
    enabled: true,
    max: 8,
    used: 5,
    idle_days: 14,
    host_branch: 'main',
    worktrees: [],
    orphans: [],
    ...patch
  }
}

function worktreesRow(container: HTMLElement): HTMLButtonElement | undefined {
  return [...container.querySelectorAll<HTMLButtonElement>('aside button')].find((button) =>
    button.textContent?.includes('Worktrees')
  )
}

type Row = Partial<ChatSession> & { id: string; title: string }

function session(overrides: Row): ChatSession {
  return {
    id: overrides.id,
    title: overrides.title,
    has_pending_agent: overrides.has_pending_agent ?? false,
    turn_display: overrides.turn_display ?? 'idle',
    worktree: overrides.worktree ?? null
  } as ChatSession
}

const SESSIONS = [
  session({ id: 's1', title: 'Fix the parser' }),
  session({ id: 's2', title: 'Render the top bar' }),
  session({ id: 's3', title: 'Write the docs' })
]

const noop = () => {}

beforeEach(() => {
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.resolve(new Response('Ok', { status: 200 })))
  )
  patchWorkspaces({
    workspaces: [{ id: 'w1', name: 'Robi', root: '/Users/me/robi', created_at: 'now' }],
    activeWorkspaceId: 'w1'
  })
})

afterEach(() => {
  vi.unstubAllGlobals()
  patchWorkspaces({ workspaces: [], activeWorkspaceId: null })
  patchWorktrees({ list: null, workspaceId: null, listOpen: false })
})

function mount(props: Partial<Parameters<typeof Sidebar>[0]> = {}) {
  const history = createMemoryHistory()
  history.set({ value: '/sessions/s1', replace: true, scroll: false })
  const container = document.createElement('div')
  document.body.appendChild(container)
  const merged = {
    sessions: SESSIONS,
    activeSessionId: 's1',
    onSelectSession: noop,
    onNewSession: noop,
    onRenameSession: noop,
    onDeleteSession: noop,
    ...props
  }
  const dispose = render(
    () => (
      <MemoryRouter history={history} root={(root) => root.children}>
        <Route path="/*" component={() => <Sidebar {...merged} />} />
      </MemoryRouter>
    ),
    container
  )
  return { container, dispose }
}

function rowTitles(container: HTMLElement): string[] {
  return [...container.querySelectorAll('li > button')].map(
    (button) =>
      [...button.querySelectorAll('span')].find((span) => !span.hasAttribute('aria-hidden'))
        ?.textContent ?? ''
  )
}

describe('Sidebar', () => {
  it('renders the navigation rows and every session', () => {
    const { container, dispose } = mount()
    const labels = [...container.querySelectorAll('button')].map((button) =>
      button.textContent?.trim()
    )
    // Nav rows read New chat, Search, Workspaces, then Settings in the footer.
    expect(labels).toContain('New chat')
    expect(labels).toContain('Search')
    expect(labels).toContain('Workspaces')
    expect(labels).toContain('Settings')
    expect(rowTitles(container)).toEqual(['Fix the parser', 'Render the top bar', 'Write the docs'])
    dispose()
  })

  it('selects a session on click and marks the active row', () => {
    const picked: string[] = []
    const { container, dispose } = mount({ onSelectSession: (id) => picked.push(id) })
    const active = container.querySelector('li button[aria-current="page"]')
    expect(active?.textContent).toContain('Fix the parser')
    const target = [...container.querySelectorAll<HTMLButtonElement>('li > button')].find(
      (button) => button.textContent?.includes('Render the top bar')
    )
    target!.click()
    expect(picked).toEqual(['s2'])
    dispose()
  })

  it('marks a running session with a spinner and an approval with a dot', () => {
    const { container, dispose } = mount({
      sessions: [
        session({ id: 's1', title: 'Fix the parser', turn_display: 'awaiting_approval' }),
        session({ id: 's2', title: 'Render the top bar', has_pending_agent: true })
      ],
      activeSessionId: 's1'
    })
    const first = container.querySelector('li > button')
    expect(first?.getAttribute('aria-label')).toContain('waiting on approval')
    expect(first?.querySelector('span[aria-hidden="true"]')).not.toBeNull()
    const second = [...container.querySelectorAll('li > button')][1]
    expect(second?.getAttribute('aria-label')).toContain('agent running')
    dispose()
  })

  it('opens session search from the nav row', async () => {
    const { container, dispose } = mount()
    const search = [...container.querySelectorAll<HTMLButtonElement>('aside button')].find(
      (button) => button.textContent?.trim() === 'Search'
    )
    expect(search).toBeDefined()
    expect(search?.querySelector('svg')).not.toBeNull()
    search!.click()
    await Promise.resolve()
    expect(document.body.querySelector('[role="dialog"]')).not.toBeNull()
    dispose()
  })

  it('starts at five rows and grows by ten', async () => {
    const many = Array.from({ length: 20 }, (_, index) =>
      session({ id: `m${index}`, title: `Session ${index}` })
    )
    const { container, dispose } = mount({ sessions: many, activeSessionId: 'm0' })
    expect(rowTitles(container)).toHaveLength(5)

    const more = [...container.querySelectorAll<HTMLButtonElement>('button')].find(
      (button) => button.textContent?.trim() === 'Show more'
    )
    more!.click()
    await Promise.resolve()
    expect(rowTitles(container)).toHaveLength(15)

    const last = [...container.querySelectorAll<HTMLButtonElement>('button')].find(
      (button) => button.textContent?.trim() === 'Show more'
    )
    last!.click()
    await Promise.resolve()
    expect(rowTitles(container)).toHaveLength(20)
    expect(
      [...container.querySelectorAll('button')].some(
        (button) => button.textContent?.trim() === 'Show more'
      )
    ).toBe(false)
    dispose()
  })

  it('keeps a selected session below the fold visible', () => {
    const many = Array.from({ length: 20 }, (_, index) =>
      session({ id: `m${index}`, title: `Session ${index}` })
    )
    const { container, dispose } = mount({ sessions: many, activeSessionId: 'm8' })
    const titles = rowTitles(container)
    expect(titles).toHaveLength(9)
    expect(titles[8]).toBe('Session 8')
    expect(container.querySelector('li button[aria-current="page"]')?.textContent).toContain(
      'Session 8'
    )
    dispose()
  })

  it('asks to rename and delete through the row actions', () => {
    const renamed: string[] = []
    const deleted: string[] = []
    const { container, dispose } = mount({
      onRenameSession: (id) => renamed.push(id),
      onDeleteSession: (id) => deleted.push(id)
    })
    container
      .querySelector<HTMLButtonElement>('button[aria-label="Rename Fix the parser"]')!
      .click()
    container
      .querySelector<HTMLButtonElement>('button[aria-label="Delete Fix the parser"]')!
      .click()
    expect(renamed).toEqual(['s1'])
    expect(deleted).toEqual(['s1'])
    dispose()
  })

  it('disables every control while the store loads', () => {
    const { container, dispose } = mount({ disabled: true })
    // The workspace switcher belongs to the workspace store, not the session
    // list, and a switch during a load is safe; every session control locks.
    const buttons = [
      ...container.querySelectorAll<HTMLButtonElement>('aside button:not([aria-haspopup])')
    ]
    expect(buttons.length).toBeGreaterThan(0)
    expect(buttons.every((button) => button.disabled)).toBe(true)
    dispose()
  })

  it('hides the Worktrees row unless the workspace uses worktrees', () => {
    patchWorktrees({ list: worktreeList({ enabled: false }), workspaceId: 'w1' })
    const { container, dispose } = mount()
    expect(worktreesRow(container)).toBeUndefined()
    dispose()
  })

  it('shows the Worktrees row between Search and Workspaces with its count', () => {
    patchWorktrees({ list: worktreeList(), workspaceId: 'w1' })
    const { container, dispose } = mount()
    const labels = [...container.querySelectorAll('aside > button')].map((button) =>
      button.textContent?.replace(/\d+\/\d+$/, '').trim()
    )
    const search = labels.indexOf('Search')
    expect(labels[search + 1]).toBe('Worktrees')
    expect(labels[search + 2]).toBe('Workspaces')
    const count = container.querySelector('[data-testid="worktree-count"]')
    expect(count?.textContent).toBe('5/8')
    expect(count?.hasAttribute('data-full')).toBe(false)
    dispose()
  })

  it('uses the warning tone at the cap and opens the dialog', () => {
    patchWorktrees({ list: worktreeList({ used: 8 }), workspaceId: 'w1' })
    const { container, dispose } = mount()
    const count = container.querySelector('[data-testid="worktree-count"]')
    expect(count?.textContent).toBe('8/8')
    expect(count?.getAttribute('data-full')).toBe('true')
    worktreesRow(container)!.click()
    expect(worktrees.listOpen).toBe(true)
    dispose()
  })

  it('ignores a list read for another workspace', () => {
    patchWorktrees({ list: worktreeList(), workspaceId: 'w2' })
    const { container, dispose } = mount()
    expect(worktreesRow(container)).toBeUndefined()
    dispose()
  })

  it('marks a session that holds a worktree, dim once removed', () => {
    const tree = {
      path: '/work/.robi/worktrees/a',
      branch: 'robi/fix-a',
      base: '0'.repeat(40),
      base_ref: 'HEAD',
      state: 'ready',
      branch_source: 'generated',
      merge_sync: false
    }
    const { container, dispose } = mount({
      sessions: [
        session({ id: 's1', title: 'Fix the parser', worktree: tree }),
        session({
          id: 's2',
          title: 'Render the top bar',
          worktree: { ...tree, branch: 'robi/fix-b', state: 'removed' }
        }),
        session({ id: 's3', title: 'Write the docs' })
      ]
    })
    const rows = [...container.querySelectorAll<HTMLButtonElement>('li > button')]
    expect(rows[0]!.querySelector('[data-testid="session-tree-mark"]')).not.toBeNull()
    expect(rows[0]!.title).toContain('robi/fix-a')
    expect(rows[1]!.querySelector('[data-testid="session-tree-mark"]')).not.toBeNull()
    expect(rows[1]!.title).toContain('robi/fix-b (worktree removed)')
    expect(rows[2]!.querySelector('[data-testid="session-tree-mark"]')).toBeNull()
    dispose()
  })
})
