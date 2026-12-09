import { render } from 'solid-js/web'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { MergePreview } from '../../api/worktrees'

vi.mock('../../api/worktrees', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/worktrees')>()),
  previewMerge: vi.fn(),
  startMerge: vi.fn(),
  commitWorktree: vi.fn()
}))

import { commitWorktree, previewMerge, startMerge } from '../../api/worktrees'
import type { WorktreeDetail } from '../../api/sessions'
import { patchWorktrees, worktrees } from '../../state/worktreeStore'
import type { MergeStatus } from '../../api/worktrees'
import { MergeDialog, TARGET_DEBOUNCE_MS } from './MergeDialog'

function preview(patch: Partial<MergePreview> = {}): MergePreview {
  return {
    session_branch: 'robi/fix-login-0193ab12',
    host_branch: 'main',
    target: 'main',
    target_status: 'host',
    base_label: 'origin/main at 4f1c2ab',
    branches: [
      { name: 'main', is_host: true, checked_out_at: '/work/app' },
      { name: 'release/1.4', is_host: false, checked_out_at: null }
    ],
    conflicts: [],
    files: 6,
    commits: 3,
    tree_dirty: [],
    host_dirty: [],
    strategy: 'merge',
    message: 'Fix the login form',
    has_check: false,
    merge: { status: 'idle', files: [] },
    ...patch
  }
}

const mounted: (() => void)[] = []
let changed: string[] = []

function mount() {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(render(() => <MergeDialog onChanged={(id) => changed.push(id)} />, container))
}

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await Promise.resolve()
  }
}

async function waitDebounce() {
  await new Promise((resolve) => setTimeout(resolve, TARGET_DEBOUNCE_MS + 20))
  await settle()
}

function dialog(): HTMLElement {
  return document.querySelector<HTMLElement>('[data-testid="merge-dialog"]')!
}

function submit(): HTMLButtonElement {
  return document.querySelector<HTMLButtonElement>('[data-testid="merge-submit"]')!
}

function openStrategyMenu(): HTMLElement {
  const trigger = document.querySelector<HTMLButtonElement>(
    '[data-testid="merge-strategy-trigger"]'
  )!
  trigger.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0 }))
  trigger.click()
  return document.querySelector<HTMLElement>('[data-testid="merge-strategy-menu"]')!
}

function choose(item: HTMLElement) {
  item.dispatchEvent(
    new PointerEvent('pointerdown', { bubbles: true, button: 0, pointerType: 'mouse' })
  )
  item.dispatchEvent(
    new PointerEvent('pointerup', { bubbles: true, button: 0, pointerType: 'mouse' })
  )
  item.click()
}

function typeTarget(value: string) {
  const input = document.querySelector<HTMLInputElement>('input[aria-label="Target branch"]')!
  input.value = value
  input.dispatchEvent(new InputEvent('input', { bubbles: true }))
}

beforeEach(() => {
  changed = []
  localStorage.clear()
  patchWorktrees({ mergeSessionId: 's1', ticks: {} })
})

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  vi.mocked(previewMerge).mockReset()
  vi.mocked(startMerge).mockReset()
  vi.mocked(commitWorktree).mockReset()
  patchWorktrees({ mergeSessionId: null })
})

describe('MergeDialog', () => {
  it('defaults to the host branch and names the button after it', async () => {
    vi.mocked(previewMerge).mockResolvedValue(preview())
    mount()
    await settle()
    expect(previewMerge).toHaveBeenCalledWith('s1', { target: null, from: 'host' })
    const input = document.querySelector<HTMLInputElement>('input[aria-label="Target branch"]')!
    expect(input.value).toBe('main')
    expect(document.querySelector('[data-testid="merge-target-status"]')?.textContent).toBe(
      'main · checked out in the main checkout'
    )
    const options = [...dialog().querySelectorAll('datalist option')].map((option) =>
      option.getAttribute('value')
    )
    expect(options).toEqual(['main', 'release/1.4'])
    expect(submit().textContent).toBe('Create a merge commit')
    expect(submit().disabled).toBe(false)
    expect(dialog().querySelector('[data-testid="merge-start-from"]')).toBeNull()
  })

  it('picks the strategy from the chevron menu and remembers it', async () => {
    vi.mocked(previewMerge).mockResolvedValue(preview({ strategy: 'rebase', commits: 1 }))
    vi.mocked(startMerge).mockResolvedValue({ status: 'conflicted', files: ['a.ts'] })
    mount()
    await settle()
    expect(submit().textContent).toBe('Rebase and merge')

    const menu = openStrategyMenu()
    const items = [...menu.querySelectorAll<HTMLElement>('[role="menuitemradio"]')]
    expect(items.map((item) => item.querySelector('span:last-child span')?.textContent)).toEqual([
      'Rebase and merge',
      'Create a merge commit',
      'Squash and merge'
    ])
    expect(items[0]!.textContent).toContain('The 1 commit from this branch will be rebased')
    expect(items[0]!.getAttribute('aria-checked')).toBe('true')

    choose(menu.querySelector<HTMLElement>('[data-testid="merge-strategy-squash"]')!)
    await settle()
    expect(submit().textContent).toBe('Squash and merge')
    expect(localStorage.getItem('robi.mergeStrategy')).toBe('squash')

    submit().click()
    await settle()
    expect(vi.mocked(startMerge).mock.calls[0]![1].strategy).toBe('squash')
  })

  it('starts on the stored strategy over the setting', async () => {
    localStorage.setItem('robi.mergeStrategy', 'merge')
    vi.mocked(previewMerge).mockResolvedValue(preview({ strategy: 'rebase' }))
    mount()
    await settle()
    expect(submit().textContent).toBe('Create a merge commit')
  })

  it('ignores a stored value that is not a strategy', async () => {
    localStorage.setItem('robi.mergeStrategy', 'octopus')
    vi.mocked(previewMerge).mockResolvedValue(preview({ strategy: 'rebase' }))
    mount()
    await settle()
    expect(submit().textContent).toBe('Rebase and merge')
  })

  it('does not take its own running merge for another one', async () => {
    vi.mocked(previewMerge).mockResolvedValue(preview())
    let land: (status: MergeStatus) => void = () => {}
    vi.mocked(startMerge).mockReturnValue(new Promise((resolve) => (land = resolve)))
    mount()
    await settle()
    submit().click()
    await settle()
    // The server stored the merge; the update refetches a preview that reports it.
    vi.mocked(previewMerge).mockResolvedValue(
      preview({ merge: { status: 'integrated', files: [] } })
    )
    worktrees.noteSessionUpdate('s1')
    await settle()
    expect(submit().textContent).toBe('Merging…')
    expect(dialog().textContent).not.toContain('already running')
    land({ status: 'merged', files: [], target: 'main', commit: 'a'.repeat(40) })
    await settle()
    expect(document.querySelector('[data-testid="merge-result"]')?.textContent).toContain('main')
  })

  it('previews a new branch after typing and offers a start point', async () => {
    vi.mocked(previewMerge).mockImplementation(async (_id, options) =>
      options?.target === 'feature/ENG-123'
        ? preview({ target: 'feature/ENG-123', target_status: 'new' })
        : preview()
    )
    mount()
    await settle()
    typeTarget('feature/ENG-123')
    expect(submit().disabled).toBe(true)
    await waitDebounce()
    expect(previewMerge).toHaveBeenLastCalledWith('s1', { target: 'feature/ENG-123', from: 'host' })
    expect(document.querySelector('[data-testid="merge-target-status"]')?.textContent).toBe(
      'feature/ENG-123 · new branch'
    )
    const startFrom = dialog().querySelector<HTMLElement>('[data-testid="merge-start-from"]')!
    expect(startFrom.textContent).toContain('main')
    expect(startFrom.textContent).toContain('origin/main at 4f1c2ab')
    expect(submit().textContent).toBe('Create a merge commit')

    vi.mocked(startMerge).mockResolvedValue({ status: 'conflicted', files: ['a.ts'] })
    const base = startFrom.querySelectorAll<HTMLInputElement>('input[type="radio"]')[1]!
    base.click()
    await settle()
    expect(previewMerge).toHaveBeenLastCalledWith('s1', { target: 'feature/ENG-123', from: 'base' })
    submit().click()
    await settle()
    expect(startMerge).toHaveBeenCalledWith('s1', {
      target: 'feature/ENG-123',
      from: 'base',
      strategy: 'merge',
      message: 'Fix the login form',
      remove: true
    })
    // The card above the composer takes a conflict over.
    expect(worktrees.mergeSessionId).toBeNull()
    expect(changed).toEqual(['s1'])
  })

  it('names an existing branch that is not checked out', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      preview({ target: 'release/1.4', target_status: 'existing' })
    )
    mount()
    await settle()
    expect(document.querySelector('[data-testid="merge-target-status"]')?.textContent).toBe(
      'release/1.4 · exists, not checked out'
    )
  })

  it('disables merge for a refused target', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      preview({
        target: 'robi/other',
        target_status: 'refused',
        target_refusal: 'checked out in another session at /work/app/.robi/worktrees/x'
      })
    )
    mount()
    await settle()
    expect(document.querySelector('[data-testid="merge-target-status"]')?.textContent).toContain(
      'checked out in another session'
    )
    expect(submit().disabled).toBe(true)
  })

  it('says why merging is unavailable and disables it', async () => {
    vi.mocked(previewMerge).mockResolvedValue(preview({ unavailable: 'git 2.38 or later needed' }))
    mount()
    await settle()
    expect(dialog().querySelector('[data-testid="merge-unavailable"]')?.textContent).toBe(
      'git 2.38 or later needed'
    )
    expect(submit().disabled).toBe(true)
  })

  it('commits uncommitted work before merging', async () => {
    vi.mocked(previewMerge)
      .mockResolvedValueOnce(preview({ tree_dirty: ['src/a.ts', 'src/b.ts'] }))
      .mockResolvedValue(preview())
    vi.mocked(commitWorktree).mockResolvedValue({} as WorktreeDetail)
    mount()
    await settle()
    const section = (name: string) =>
      dialog().querySelector<HTMLElement>(`[data-testid="merge-${name}-section"]`)!
    // Dirty: the commit step is open, the merge step is only its muted header.
    expect(section('commit').getAttribute('aria-disabled')).toBe('false')
    expect(section('commit').textContent).toContain('2 uncommitted files')
    expect(section('merge').getAttribute('aria-disabled')).toBe('true')
    expect(section('merge').textContent).toBe('MergeCommit the changes first')
    expect(dialog().querySelector('input[aria-label="Target branch"]')).toBeNull()
    expect(submit().disabled).toBe(true)
    const dirty = dialog().querySelector<HTMLElement>('[data-testid="merge-tree-dirty"]')!
    const commit = [...dirty.querySelectorAll('button')].find(
      (button) => button.textContent === 'Commit'
    )!
    commit.click()
    await settle()
    expect(commitWorktree).toHaveBeenCalledWith('s1', 'Fix the login form')
    // Clean: the commit step is a muted header, the merge step is open.
    expect(dialog().querySelector('[data-testid="merge-tree-dirty"]')).toBeNull()
    expect(section('commit').getAttribute('aria-disabled')).toBe('true')
    expect(section('commit').textContent).toBe('Commit changesNothing to commit')
    expect(section('merge').getAttribute('aria-disabled')).toBe('false')
    expect(section('merge').querySelector('input[aria-label="Target branch"]')).not.toBeNull()
    expect(submit().disabled).toBe(false)
  })

  it('warns about the host checkout and lists preview conflicts', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      preview({ host_dirty: ['README.md'], conflicts: ['src/login.ts'] })
    )
    mount()
    await settle()
    expect(dialog().querySelector('[data-testid="merge-host-dirty"]')?.textContent).toContain(
      'README.md'
    )
    expect(dialog().querySelector('[data-testid="merge-conflicts"]')?.textContent).toContain(
      'src/login.ts'
    )
  })

  it('shows the landed commit and the push command', async () => {
    vi.mocked(previewMerge).mockResolvedValue(preview())
    vi.mocked(startMerge).mockResolvedValue({
      status: 'merged',
      files: [],
      target: 'main',
      commit: '4f1c2ab9e0d1',
      push_command: 'git push -u origin main',
      removed: true
    })
    mount()
    await settle()
    const remove = dialog().querySelector<HTMLInputElement>('input[type="checkbox"]')!
    expect(remove.checked).toBe(true)
    submit().click()
    await settle()
    expect(dialog().querySelector('[data-testid="merge-result"]')?.textContent).toContain(
      'Merged into main at 4f1c2ab'
    )
    expect(dialog().querySelector('[data-testid="merge-push-command"]')?.textContent).toBe(
      'git push -u origin main'
    )
    expect(worktrees.mergeSessionId).toBe('s1')
  })
})
