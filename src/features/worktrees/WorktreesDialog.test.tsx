import { render } from 'solid-js/web'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { WorktreeEntry, WorktreeList } from '../../api/worktrees'

vi.mock('../../api/worktrees', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/worktrees')>()),
  listWorktrees: vi.fn(),
  removeWorktree: vi.fn(),
  removeOrphan: vi.fn()
}))

import { listWorktrees, removeOrphan, removeWorktree } from '../../api/worktrees'
import { patchWorktrees, worktrees } from '../../state/worktreeStore'
import { WorktreesDialog } from './WorktreesDialog'

const DAY = 24 * 60 * 60 * 1000

function entry(patch: Partial<WorktreeEntry> & { session_id: string }): WorktreeEntry {
  return {
    title: 'Fix the login form',
    last_used_at: new Date(Date.now() - 3 * DAY).toISOString(),
    last_active_at: new Date(Date.now() - 3 * DAY).toISOString(),
    on_disk: true,
    commits: 3,
    uncommitted: 4,
    behind: 12,
    prune_at: new Date(Date.now() + 2 * DAY - 1000).toISOString(),
    ...patch,
    worktree: {
      path: `/work/app/.robi/worktrees/${patch.session_id}`,
      branch: `robi/${patch.session_id}`,
      base: '0'.repeat(40),
      base_ref: 'origin/main',
      branch_source: 'generated',
      merge_sync: false,
      state: 'ready',
      ...patch.worktree
    }
  }
}

function list(patch: Partial<WorktreeList> = {}): WorktreeList {
  return {
    enabled: true,
    max: 8,
    used: 5,
    idle_days: 14,
    host_branch: 'main',
    worktrees: [
      entry({ session_id: '0193ab12aaaa' }),
      entry({
        session_id: '0193cd34bbbb',
        title: null,
        on_disk: false,
        commits: null,
        uncommitted: null,
        behind: null,
        prune_at: null
      }),
      entry({
        session_id: '0193ef56cccc',
        title: 'Old work',
        prune_at: null,
        worktree: {
          path: '',
          branch: 'robi/old',
          base: '0'.repeat(40),
          base_ref: 'HEAD',
          branch_source: 'generated',
          merge_sync: false,
          state: 'removed',
          message: 'removed after 15 days idle'
        }
      })
    ],
    orphans: [
      {
        name: 'stray',
        path: '/work/app/.robi/worktrees/stray',
        missing: false,
        registered: true
      }
    ],
    ...patch
  }
}

const mounted: (() => void)[] = []
let opened: string[] = []
let removed: string[] = []

function mount() {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(
    render(
      () => (
        <WorktreesDialog
          onOpenSession={(id) => opened.push(id)}
          onRemoved={(id) => removed.push(id)}
        />
      ),
      container
    )
  )
}

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await Promise.resolve()
  }
}

function rows(): HTMLElement[] {
  return [...document.querySelectorAll<HTMLElement>('[data-testid="worktree-row"]')]
}

function buttons(root: ParentNode): HTMLButtonElement[] {
  return [...root.querySelectorAll<HTMLButtonElement>('button')]
}

function button(root: ParentNode, label: string): HTMLButtonElement | undefined {
  return buttons(root).find((item) => item.textContent?.trim() === label)
}

beforeEach(() => {
  opened = []
  removed = []
  vi.mocked(listWorktrees).mockResolvedValue(list())
  patchWorktrees({ list: list(), workspaceId: 'w1', listOpen: true, mergeSessionId: null })
})

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  vi.mocked(listWorktrees).mockReset()
  vi.mocked(removeWorktree).mockReset()
  vi.mocked(removeOrphan).mockReset()
  patchWorktrees({ list: null, workspaceId: null, listOpen: false, mergeSessionId: null })
})

describe('WorktreesDialog', () => {
  it('heads the list with the cap and the idle rule', () => {
    mount()
    const summary = document.querySelector('[data-testid="worktrees-summary"]')
    expect(summary?.textContent).toContain('5 of 8 worktrees')
    expect(summary?.textContent).toContain('Idle trees are removed after 14 days')
  })

  it('says idle trees are kept when the job is off', () => {
    patchWorktrees({ list: list({ idle_days: 0 }) })
    mount()
    expect(document.querySelector('[data-testid="worktrees-summary"]')?.textContent).toContain(
      'Idle trees are kept'
    )
  })

  it('shows each tree with its branch, state, idle time, and counts', () => {
    mount()
    const [ready, missing, gone] = rows()
    const text = ready!.textContent ?? ''
    expect(text).toContain('Fix the login form')
    expect(text).toContain('robi/0193ab12aaaa')
    expect(text).toContain('Ready')
    expect(text).toContain('idle 3 days')
    expect(text).toContain('removed in 2 days')
    expect(text).toContain('+3 commits · 4 uncommitted · 12 behind main')
    expect(text).not.toContain('Missing')

    expect(missing!.textContent).toContain('Untitled · cd34bbbb')
    expect(missing!.textContent).toContain('Missing')

    expect(gone!.textContent).toContain('Removed')
    expect(gone!.textContent).toContain('removed after 15 days idle')
  })

  it('offers merge only for a ready tree on disk, and remove for every live tree', () => {
    mount()
    const [ready, missing, gone] = rows()
    expect(buttons(ready!).map((item) => item.textContent)).toEqual([
      'Open session',
      'Merge into branch…',
      'Remove…'
    ])
    expect(buttons(missing!).map((item) => item.textContent)).toEqual(['Open session', 'Remove…'])
    expect(buttons(gone!).map((item) => item.textContent)).toEqual(['Open session'])
  })

  it('opens a session and the merge dialog from a row', () => {
    mount()
    button(rows()[0]!, 'Open session')!.click()
    expect(opened).toEqual(['0193ab12aaaa'])
    expect(worktrees.listOpen).toBe(false)

    patchWorktrees({ listOpen: true })
    button(rows()[0]!, 'Merge into branch…')!.click()
    expect(worktrees.mergeSessionId).toBe('0193ab12aaaa')
    expect(worktrees.listOpen).toBe(false)
  })

  it('confirms a removal by naming what is kept', async () => {
    vi.mocked(removeWorktree).mockResolvedValue(undefined)
    mount()
    button(rows()[0]!, 'Remove…')!.click()
    await settle()
    const confirm = document.querySelector<HTMLElement>('[data-testid="remove-worktree-dialog"]')!
    expect(confirm.textContent).toContain('The chat and branch robi/0193ab12aaaa are kept.')
    expect(confirm.textContent).toContain(
      '4 uncommitted files are saved and restored when you send again.'
    )
    button(confirm, 'Remove worktree')!.click()
    await settle()
    expect(removeWorktree).toHaveBeenCalledWith('0193ab12aaaa')
    expect(removed).toEqual(['0193ab12aaaa'])
    expect(listWorktrees).toHaveBeenCalledWith('w1')
    expect(document.querySelector('[data-testid="remove-worktree-dialog"]')).toBeNull()
  })

  it('keeps the confirmation open with the refusal', async () => {
    vi.mocked(removeWorktree).mockRejectedValue(new Error('a turn is running'))
    mount()
    button(rows()[0]!, 'Remove…')!.click()
    await settle()
    const confirm = document.querySelector<HTMLElement>('[data-testid="remove-worktree-dialog"]')!
    button(confirm, 'Remove worktree')!.click()
    await settle()
    expect(confirm.querySelector('[role="alert"]')?.textContent).toBe('a turn is running')
    expect(removed).toEqual([])
  })

  it('lists leftover directories and removes one', async () => {
    vi.mocked(removeOrphan).mockResolvedValue()
    mount()
    const orphans = document.querySelector<HTMLElement>('[data-testid="worktree-orphans"]')!
    expect(orphans.textContent).toContain('stray')
    expect(orphans.textContent).toContain('Known to git')
    button(orphans, 'Remove')!.click()
    await settle()
    expect(removeOrphan).toHaveBeenCalledWith('w1', 'stray')
    expect(listWorktrees).toHaveBeenCalledWith('w1')
  })
})
