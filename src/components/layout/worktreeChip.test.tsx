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
  renameWorktreeBranch: vi.fn(),
  syncWorktree: vi.fn(),
  undoSquash: vi.fn()
}))

vi.mock('../../api/changeRequests', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/changeRequests')>()),
  getChangeRequest: vi.fn(),
  refreshChangeRequest: vi.fn(),
  pushBranch: vi.fn(),
  draftChangeRequest: vi.fn()
}))

import {
  draftChangeRequest,
  getChangeRequest,
  pushBranch,
  type ChangeRequestStatus
} from '../../api/changeRequests'
import { openInEditor } from '../../api/editors'
import { renameWorktreeBranch, syncWorktree, undoSquash } from '../../api/worktrees'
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
    merge_sync: false,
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
  undo_available: false,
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

const remoteStatus: ChangeRequestStatus = {
  branch: 'robi/fix-login-0193ab12',
  remote: 'origin',
  forge: 'github',
  noun: 'pull request',
  host: 'github.com',
  project: 'acme/app',
  unavailable: null,
  unavailable_fix: null,
  pushed: true,
  ahead: 2,
  uncommitted: 0,
  default_target: 'main',
  draft_default: false,
  change_request: null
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
  vi.mocked(pushBranch).mockReset()
  vi.mocked(getChangeRequest).mockResolvedValue(remoteStatus)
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

/** Open the Git submenu and return it. */
async function openGit(menu: HTMLElement): Promise<HTMLElement> {
  const trigger = menu.querySelector<HTMLElement>('[data-testid="worktree-git"]')!
  trigger.dispatchEvent(new PointerEvent('pointermove', { bubbles: true, pointerType: 'mouse' }))
  trigger.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, key: 'ArrowRight' }))
  await settle()
  return document.querySelector<HTMLElement>('[data-testid="worktree-git-menu"]')!
}

function menuItem(menu: HTMLElement, label: string): HTMLElement | undefined {
  return [...menu.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
    (item) => item.textContent?.trim() === label
  )
}

vi.mocked(getChangeRequest).mockResolvedValue(remoteStatus)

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

  it('opens a short menu: the branch and change counts, no path, base, or log', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const trigger = container.querySelector<HTMLButtonElement>('[data-testid="worktree-chip"]')!
    trigger.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0 }))
    trigger.click()
    await settle()

    const menu = document.querySelector('[data-testid="worktree-menu"]')
    expect(menu).not.toBeNull()
    const text = menu!.textContent ?? ''
    expect(text).toContain('robi/fix-login-0193ab12')
    // Short in the menu; the panel spells the counts out.
    expect(text).toContain('2 commits · 1 uncommitted')
    expect(text).not.toContain('/work/app/.robi/worktrees/0193ab12')
    expect(text).not.toContain('origin/main @ abcdef01')
    expect(text).not.toContain('0193ab12.log')
    const copies = [...menu!.querySelectorAll('[aria-label^="Copy"]')].map((item) =>
      item.getAttribute('aria-label')
    )
    expect(copies).toEqual(['Copy branch'])
    // The sidebar has the worktrees list; the menu does not repeat it.
    expect(menuItem(menu as HTMLElement, 'Worktrees…')).toBeUndefined()
    expect(getWorktree).toHaveBeenCalledWith('s1')
  })

  it('asks the window bar for the environment panel from More details', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    const opened: string[] = []
    const container = mount(() => (
      <WorktreeChip sessionId="s1" worktree={worktree()} onDetails={() => opened.push('panel')} />
    ))
    const menu = openMenu(container)
    await settle()
    choose(menuItem(menu, 'More details')!)
    await settle()
    expect(opened).toEqual(['panel'])
  })

  it('opens the merge dialog from the menu', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const menu = openMenu(container)
    await settle()
    choose(menuItem(menu, 'Merge into branch…')!)
    await settle()
    expect(worktrees.mergeSessionId).toBe('s1')
  })

  it('offers commit, squash, and sync, and undo only when there is one', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const menu = openMenu(container)
    await settle()
    // Merge stays on the top level; the rest sit under Git.
    expect(menuItem(menu, 'Merge into branch…')).toBeDefined()
    expect(menuItem(menu, 'Commit (1)')).toBeUndefined()
    const git = await openGit(menu)
    expect(menuItem(git, 'Commit (1)')).toBeDefined()
    expect(menuItem(git, 'Squash')).toBeDefined()
    expect(menuItem(git, 'Sync with base')).toBeDefined()
    expect(menuItem(git, 'Rename branch')).toBeDefined()
    expect(menuItem(git, 'Undo squash')).toBeUndefined()
  })

  it('greys out Commit on a clean tree', async () => {
    vi.mocked(getWorktree).mockResolvedValue({ ...detail, uncommitted: 0 })
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const git = await openGit(openMenu(container))
    const commit = git.querySelector<HTMLElement>('[data-testid="worktree-commit"]')!
    expect(commit.textContent?.trim()).toBe('Commit')
    expect(commit.hasAttribute('data-disabled')).toBe(true)
    expect(commit.getAttribute('title')).toBe('Nothing to commit')
  })

  it('marks a conflict on the chip and leads the menu with Solve conflict', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    patchWorktrees({ merges: { s1: { status: 'conflicted', files: ['a.ts'] } } })
    const container = mount(() => (
      <WorktreeChip sessionId="s1" worktree={worktree({ merge_target: 'main' })} />
    ))
    expect(container.querySelector('[data-testid="worktree-conflict-dot"]')).not.toBeNull()
    const trigger = container.querySelector('[data-testid="worktree-chip"]')!
    expect(trigger.getAttribute('aria-label')).toContain('conflict to solve')
    const menu = openMenu(container)
    await settle()
    const solve = menu.querySelector<HTMLElement>('[data-testid="worktree-solve-conflict"]')!
    expect(solve.textContent).toContain('Solve conflict')
    choose(solve)
    await settle()
    expect(worktrees.conflictSessionId).toBe('s1')
    patchWorktrees({ merges: {}, conflictSessionId: null })
  })

  it('shows no conflict mark once the merge is gone from the row', () => {
    patchWorktrees({ merges: { s1: { status: 'conflicted', files: ['a.ts'] } } })
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    expect(container.querySelector('[data-testid="worktree-conflict-dot"]')).toBeNull()
    patchWorktrees({ merges: {} })
  })

  it('pushes from its dialog, and asks before a force push', async () => {
    localStorage.removeItem('robi.nextStep.push.openRequest')
    vi.mocked(getWorktree).mockResolvedValue({ ...detail, uncommitted: 0 })
    vi.mocked(pushBranch)
      .mockResolvedValueOnce({
        pushed: false,
        needs_force: true,
        message: '! [rejected] (non-fast-forward)',
        status: remoteStatus
      })
      .mockResolvedValueOnce({
        pushed: true,
        needs_force: false,
        message: null,
        status: { ...remoteStatus, ahead: 0 }
      })
    const changed: string[] = []
    const container = mount(() => (
      <WorktreeChip sessionId="s1" worktree={worktree()} onChanged={(id) => changed.push(id)} />
    ))
    const menu = openMenu(container)
    await settle()
    choose(menuItem(await openGit(menu), 'Push (2)…')!)
    await settle()
    const pushDialog = document.querySelector<HTMLElement>('[data-testid="push-dialog"]')!
    expect(pushDialog.textContent).toContain('2 commits ahead')
    expect(
      document.querySelector<HTMLInputElement>('[data-testid="push-open-request-next"]')!.checked
    ).toBe(false)
    document.querySelector<HTMLButtonElement>('[data-testid="push-submit"]')!.click()
    await settle()
    expect(pushBranch).toHaveBeenCalledWith('s1')
    expect(document.querySelector('[data-testid="push-dialog"]')).toBeNull()
    const dialog = document.querySelector<HTMLElement>('[data-testid="force-push-dialog"]')!
    expect(dialog.textContent).toContain('Force push robi/fix-login-0193ab12?')
    expect(dialog.textContent).toContain('will be lost')
    expect(changed).toEqual([])
    dialog.querySelector<HTMLButtonElement>('[data-testid="force-push-confirm"]')!.click()
    await settle()
    expect(pushBranch).toHaveBeenLastCalledWith('s1', true)
    expect(changed).toEqual(['s1'])
    expect(document.querySelector('[data-testid="change-request-dialog"]')).toBeNull()
  })

  it('opens the pull request dialog after the push when asked, and remembers the choice', async () => {
    localStorage.removeItem('robi.nextStep.push.openRequest')
    vi.mocked(getWorktree).mockResolvedValue({ ...detail, uncommitted: 0 })
    vi.mocked(draftChangeRequest).mockResolvedValue({
      title: 'Fix login',
      body: '',
      target: 'main'
    })
    vi.mocked(pushBranch).mockResolvedValue({
      pushed: true,
      needs_force: false,
      message: null,
      status: { ...remoteStatus, ahead: 0 }
    })
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const menu = openMenu(container)
    await settle()
    choose(menuItem(await openGit(menu), 'Push (2)…')!)
    await settle()
    document.querySelector<HTMLInputElement>('[data-testid="push-open-request-next"]')!.click()
    await settle()
    expect(localStorage.getItem('robi.nextStep.push.openRequest')).toBe('1')
    document.querySelector<HTMLButtonElement>('[data-testid="push-submit"]')!.click()
    await settle()
    const request = document.querySelector<HTMLElement>('[data-testid="change-request-dialog"]')!
    expect(request.textContent).toContain('Open pull request')
    expect(request.textContent).toContain('The branch is pushed.')
    localStorage.removeItem('robi.nextStep.push.openRequest')
  })

  it('says the Git submenu is reading while its counts are in flight', async () => {
    vi.mocked(getWorktree).mockReturnValue(new Promise(() => {}))
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const menu = openMenu(container)
    await settle()
    expect(menu.querySelector('[data-testid="worktree-reading"]')).not.toBeNull()
    const git = await openGit(menu)
    expect(git.querySelector('[data-testid="worktree-git-reading"]')!.textContent).toContain(
      'Reading the branch…'
    )
  })

  it('turns the pull request items off with the fix when gh is not signed in', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    vi.mocked(getChangeRequest).mockResolvedValue({
      ...remoteStatus,
      forge: null,
      uncommitted: 1,
      unavailable: 'gh is not signed in to github.com',
      unavailable_fix: 'gh auth login --hostname github.com'
    })
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const menu = openMenu(container)
    await settle()
    const git = await openGit(menu)
    const open = git.querySelector<HTMLElement>('[data-testid="worktree-open-pr"]')!
    expect(open.textContent?.trim()).toBe('Open pull request…')
    expect(open.hasAttribute('data-disabled')).toBe(true)
    expect(open.getAttribute('title')).toContain('gh auth login --hostname github.com')
    // Push needs no gh.
    const push = git.querySelector<HTMLElement>('[data-testid="worktree-push"]')!
    expect(push.getAttribute('title')).toBe('Commit first')
  })

  it('syncs and undoes from the menu, then asks for the row again', async () => {
    vi.mocked(getWorktree).mockResolvedValue({ ...detail, undo_available: true })
    vi.mocked(syncWorktree).mockResolvedValue({
      status: 'synced',
      files: [],
      target: 'origin/main',
      commit: 'abc'
    })
    vi.mocked(undoSquash).mockResolvedValue(detail)
    const changed: string[] = []
    const container = mount(() => (
      <WorktreeChip sessionId="s1" worktree={worktree()} onChanged={(id) => changed.push(id)} />
    ))
    let menu = openMenu(container)
    await settle()
    choose(menuItem(await openGit(menu), 'Undo squash')!)
    await settle()
    expect(undoSquash).toHaveBeenCalledWith('s1')
    menu = openMenu(container)
    await settle()
    choose(menuItem(await openGit(menu), 'Sync with base')!)
    await settle()
    expect(syncWorktree).toHaveBeenCalledWith('s1')
    expect(changed).toEqual(['s1', 's1'])
  })

  it('renames the branch from the menu', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    vi.mocked(renameWorktreeBranch).mockResolvedValue(detail)
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    const menu = openMenu(container)
    await settle()
    choose(menuItem(await openGit(menu), 'Rename branch')!)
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
    choose(menuItem(await openGit(menu), 'Rename branch')!)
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
    expect(menuItem(menu, 'Merge into branch…')).toBeDefined()
    const git = await openGit(menu)
    expect(menuItem(git, 'Sync with base')).toBeDefined()
    expect(menuItem(git, 'Rename branch')).toBeUndefined()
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
    expect(menuItem(menu, 'Merge into branch…')).toBeUndefined()
    expect(menuItem(menu, 'More details')).toBeDefined()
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
      // One row: the label and, beside it, the chevron to the other apps.
      const chevron = menu.querySelector('[data-testid="open-in-more"]')!
      expect(chevron.getAttribute('aria-label')).toBe('Open in another app')
      expect(chevron.parentElement).toBe(menuItem(menu, 'Open in Zed')!.parentElement)
      choose(menuItem(menu, 'Open in Zed')!)
      await settle()
      expect(openInEditor).toHaveBeenCalledWith({ workspaceId: 'w1', sessionId: 's1' })
      mounted.splice(0).forEach((dispose) => dispose())
      document.body.innerHTML = ''
    }
  })
})
