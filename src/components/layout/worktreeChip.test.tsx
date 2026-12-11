import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { Worktree, WorktreeDetail } from '../../api/sessions'

vi.mock('../../api/sessions', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/sessions')>()),
  getWorktree: vi.fn()
}))

vi.mock('../../api/editors', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/editors')>()),
  listEditors: vi.fn().mockResolvedValue({
    known: [
      { id: 'zed', name: 'Zed' },
      { id: 'cursor', name: 'Cursor' }
    ],
    detected: [
      { id: 'zed', name: 'Zed' },
      { id: 'cursor', name: 'Cursor' }
    ],
    resolved: { id: 'zed', name: 'Zed' }
  }),
  openInEditor: vi.fn().mockResolvedValue(undefined)
}))

vi.mock('../../api/worktrees', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/worktrees')>()),
  renameWorktreeBranch: vi.fn()
}))

import { openInEditor } from '../../api/editors'
import { renameWorktreeBranch } from '../../api/worktrees'
import { getWorktree } from '../../api/sessions'
import { editors } from '../../state/editorStore'
import { patchWorkspaces } from '../../state/workspaceStore'
import { patchWorktrees, worktrees } from '../../state/worktreeStore'
import { WorktreeChip } from './WorktreeChip'

function worktree(patch: Partial<Worktree> = {}): Worktree {
  return {
    path: '/work/app/.robi/worktrees/0193ab12',
    branch: 'robi/fix-login-0193ab12',
    base: 'abcdef0123456789abcdef0123456789abcdef01',
    base_ref: 'origin/main',
    branch_source: 'generated',
    state: 'ready',
    setup_phase: null,
    message: null,
    phase_started_at: null,
    ...patch
  }
}

const detail: WorktreeDetail = {
  approved: true,
  base: 'abcdef0123456789abcdef0123456789abcdef01',
  base_ref: 'origin/main',
  branch: 'robi/fix-login-0193ab12',
  commits: 2,
  host_commands: [],
  host_setup: false,
  host_setup_enabled: true,
  host_teardown: [],
  include: [],
  log_path: '/work/app/.robi/worktrees/0193ab12.log',
  message: null,
  pass_env: [],
  path: '/work/app/.robi/worktrees/0193ab12',
  sandbox_commands: [],
  sandbox_setup: false,
  state: 'ready',
  uncommitted: 1
}

const mounted: (() => void)[] = []

function mount(view: () => unknown) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(render(view as never, container))
  return container
}

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await Promise.resolve()
  }
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  vi.mocked(getWorktree).mockReset()
  vi.mocked(renameWorktreeBranch).mockReset()
  patchWorktrees({ listOpen: false, mergeSessionId: null })
})

function openMenu(container: HTMLElement): HTMLElement {
  const trigger = container.querySelector<HTMLButtonElement>('[data-testid="worktree-chip"]')!
  trigger.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0 }))
  trigger.click()
  return document.querySelector<HTMLElement>('[data-testid="worktree-menu"]')!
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

function menuItem(menu: HTMLElement, label: string): HTMLElement | undefined {
  return [...menu.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
    (item) => item.textContent?.trim() === label
  )
}

describe('WorktreeChip', () => {
  it('names the branch while the session has a worktree', () => {
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    expect(container.textContent).toContain('robi/fix-login-0193ab12')
  })

  it('says "No worktree" for a session in the workspace root, the reason on hover', () => {
    const container = mount(() => (
      <WorktreeChip sessionId="s1" worktree={worktree({ state: 'root', message: 'no repo' })} />
    ))
    expect(container.querySelector('[data-testid="worktree-chip"]')).toBeNull()
    const none = container.querySelector('[data-testid="worktree-none"]')!
    expect(none.textContent).toBe('No worktree')
    expect(none.getAttribute('title')).toBe('no repo')
  })

  it('shows nothing for a session with no worktree record', () => {
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={null} />)
    expect(container.textContent).toBe('')
  })

  it('opens a menu with the path, base, and change counts', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const trigger = container.querySelector<HTMLButtonElement>('[data-testid="worktree-chip"]')!
    trigger.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0 }))
    trigger.click()
    await settle()

    const menu = document.querySelector('[data-testid="worktree-menu"]')
    expect(menu).not.toBeNull()
    const text = menu!.textContent ?? ''
    expect(text).toContain('/work/app/.robi/worktrees/0193ab12')
    expect(text).toContain('origin/main @ abcdef01')
    expect(text).toContain('2 commits on the branch, 1 uncommitted file')
    expect(text).toContain('0193ab12.log')
    const copies = [...menu!.querySelectorAll('[aria-label^="Copy"]')].map((item) =>
      item.getAttribute('aria-label')
    )
    expect(copies).toEqual(['Copy branch', 'Copy path', 'Copy base commit', 'Copy setup log'])
    expect(getWorktree).toHaveBeenCalledWith('s1')
  })

  it('opens the worktrees list and the merge dialog from the menu', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    let menu = openMenu(container)
    await settle()
    choose(menuItem(menu, 'Merge…')!)
    await settle()
    expect(worktrees.mergeSessionId).toBe('s1')

    menu = openMenu(container)
    await settle()
    choose(menuItem(menu, 'Worktrees…')!)
    await settle()
    expect(worktrees.listOpen).toBe(true)
  })

  it('renames the branch from the menu', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    vi.mocked(renameWorktreeBranch).mockResolvedValue(detail)
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const menu = openMenu(container)
    await settle()
    choose(menuItem(menu, 'Rename branch…')!)
    await settle()
    const input = document.querySelector<HTMLInputElement>('[data-testid="rename-branch-input"]')!
    expect(input.value).toBe('robi/fix-login-0193ab12')
    input.value = 'ENG-123'
    input.dispatchEvent(new InputEvent('input', { bubbles: true }))
    document.querySelector<HTMLButtonElement>('[data-testid="rename-branch-submit"]')!.click()
    await settle()
    expect(renameWorktreeBranch).toHaveBeenCalledWith('s1', 'ENG-123')
    // Kobalte keeps closed content mounted and marks it `data-closed`.
    expect(
      document.querySelector('[data-testid="rename-branch-dialog"]:not([data-closed])')
    ).toBeNull()
  })

  it('shows the refusal and keeps the dialog open', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    vi.mocked(renameWorktreeBranch).mockRejectedValue(
      new Error('`robi/fix-login-0193ab12` has been pushed, so robi does not rename it')
    )
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const menu = openMenu(container)
    await settle()
    choose(menuItem(menu, 'Rename branch…')!)
    await settle()
    const input = document.querySelector<HTMLInputElement>('[data-testid="rename-branch-input"]')!
    input.value = 'ENG-9'
    input.dispatchEvent(new InputEvent('input', { bubbles: true }))
    document.querySelector<HTMLButtonElement>('[data-testid="rename-branch-submit"]')!.click()
    await settle()
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('has been pushed')
    expect(
      document.querySelector('[data-testid="rename-branch-dialog"]:not([data-closed])')
    ).not.toBeNull()
  })

  it('offers no rename for a branch that existed before the session', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    const container = mount(() => (
      <WorktreeChip sessionId="s1" worktree={worktree({ branch_source: 'existing' })} />
    ))
    const menu = openMenu(container)
    await settle()
    expect(menuItem(menu, 'Merge…')).toBeDefined()
    expect(menuItem(menu, 'Rename branch…')).toBeUndefined()
  })

  it('dims a removed tree and explains it in the tooltip', async () => {
    const container = mount(() => (
      <WorktreeChip
        sessionId="s1"
        worktree={worktree({ state: 'removed', message: 'removed after 15 days idle' })}
      />
    ))
    const trigger = container.querySelector<HTMLElement>('[data-testid="worktree-chip"]')!
    expect(trigger.textContent).toContain('robi/fix-login-0193ab12')
    expect(trigger.getAttribute('title')).toBe('removed after 15 days idle')
    const menu = openMenu(container)
    await settle()
    expect(menuItem(menu, 'Merge…')).toBeUndefined()
    expect(menuItem(menu, 'Worktrees…')).toBeDefined()
    expect(getWorktree).not.toHaveBeenCalled()
  })

  it('opens the session folder in the resolved editor, also once the tree is merged', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    patchWorkspaces({ activeWorkspaceId: 'w1' })
    await editors.load()
    for (const state of ['ready', 'merged']) {
      vi.mocked(openInEditor).mockClear()
      const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree({ state })} />)
      const menu = openMenu(container)
      await settle()
      choose(menuItem(menu, 'Open in Zed')!)
      await settle()
      expect(openInEditor).toHaveBeenCalledWith({ workspaceId: 'w1', sessionId: 's1' })
      mounted.splice(0).forEach((dispose) => dispose())
      document.body.innerHTML = ''
    }
  })
})
