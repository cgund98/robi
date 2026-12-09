import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { Worktree, WorktreeDetail } from '../../api/sessions'

vi.mock('../../api/sessions', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/sessions')>()),
  getWorktree: vi.fn()
}))

import { getWorktree } from '../../api/sessions'
import { WorktreeChip } from './WorktreeChip'

function worktree(patch: Partial<Worktree> = {}): Worktree {
  return {
    path: '/work/app/.robi/worktrees/0193ab12',
    branch: 'robi/fix-login-0193ab12',
    base: 'abcdef0123456789abcdef0123456789abcdef01',
    base_ref: 'origin/main',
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
})

describe('WorktreeChip', () => {
  it('names the branch while the session has a worktree', () => {
    const container = mount(() => <WorktreeChip sessionId="s1" worktree={worktree()} />)
    expect(container.textContent).toContain('robi/fix-login-0193ab12')
  })

  it('shows nothing for a session in the workspace root', () => {
    const container = mount(() => (
      <WorktreeChip sessionId="s1" worktree={worktree({ state: 'root', message: 'no repo' })} />
    ))
    expect(container.querySelector('[data-testid="worktree-chip"]')).toBeNull()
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
})
