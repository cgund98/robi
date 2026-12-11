import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { Worktree, WorktreeDetail } from '../../api/sessions'

vi.mock('../../api/sessions', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/sessions')>()),
  getWorktree: vi.fn(),
  decideWorktree: vi.fn()
}))

import { decideWorktree, getWorktree } from '../../api/sessions'
import { WorktreeStatus } from './WorktreeStatus'

function worktree(patch: Partial<Worktree>): Worktree {
  return {
    path: '/work/app/.robi/worktrees/0193ab12',
    branch: 'robi/fix-login-0193ab12',
    base: '0'.repeat(40),
    base_ref: 'HEAD',
    branch_source: 'generated',
    merge_sync: false,
    state: 'ready',
    setup_phase: null,
    message: null,
    phase_started_at: null,
    ...patch
  }
}

function detail(patch: Partial<WorktreeDetail>): WorktreeDetail {
  return {
    approved: false,
    base: '0'.repeat(40),
    base_ref: 'HEAD',
    branch: 'robi/fix-login-0193ab12',
    commits: 0,
    undo_available: false,
    host_commands: ['cp .env.example .env'],
    host_setup: true,
    host_setup_enabled: true,
    host_teardown: [],
    include: [],
    log_path: '/work/app/.robi/worktrees/0193ab12.log',
    message: null,
    pass_env: [],
    path: '/work/app/.robi/worktrees/0193ab12',
    sandbox_commands: ['pnpm install'],
    sandbox_setup: true,
    state: 'awaiting_setup',
    uncommitted: 0,
    ...patch
  }
}

const mounted: (() => void)[] = []

function mount(view: () => unknown) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(render(view as never, container))
  return container
}

async function settle() {
  for (let i = 0; i < 5; i += 1) {
    await Promise.resolve()
  }
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  vi.mocked(getWorktree).mockReset()
  vi.mocked(decideWorktree).mockReset()
})

describe('WorktreeStatus', () => {
  it('lists the commands an approval runs and sends the decision', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail({}))
    vi.mocked(decideWorktree).mockResolvedValue(detail({ state: 'preparing' }))
    const decided = vi.fn()
    const container = mount(() => (
      <WorktreeStatus
        sessionId="s1"
        worktree={worktree({ state: 'awaiting_setup' })}
        onDecided={decided}
      />
    ))
    await settle()
    expect(container.textContent).toContain('$ cp .env.example .env')
    expect(container.textContent).toContain('$ pnpm install')

    const approve = [...container.querySelectorAll('button')].find(
      (button) => button.textContent === 'Approve'
    )!
    approve.click()
    await settle()
    expect(decideWorktree).toHaveBeenCalledWith('s1', 'approve')
    expect(decided).toHaveBeenCalledWith('s1')
  })

  it('shows why setup failed and offers retry', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail({ state: 'setup_failed' }))
    const container = mount(() => (
      <WorktreeStatus
        sessionId="s1"
        worktree={worktree({
          state: 'setup_failed',
          setup_phase: 'host',
          message: '`cp .env.example .env` exited with 1\n\ncp: .env.example: No such file'
        })}
        onDecided={() => {}}
      />
    ))
    await settle()
    expect(container.textContent).toContain('Worktree setup failed · host setup')
    expect(container.querySelector('pre')?.textContent).toContain('No such file')
    expect(container.textContent).toContain('0193ab12.log')
    const labels = [...container.querySelectorAll('button')].map((button) => button.textContent)
    expect(labels).toContain('Retry')
    expect(labels).toContain('Continue without setup')
  })

  it('offers no continue when the tree was never made', () => {
    vi.mocked(getWorktree).mockResolvedValue(detail({ state: 'setup_failed' }))
    const container = mount(() => (
      <WorktreeStatus
        sessionId="s1"
        worktree={worktree({ state: 'setup_failed', setup_phase: 'create', message: 'bad base' })}
        onDecided={() => {}}
      />
    ))
    const labels = [...container.querySelectorAll('button')].map((button) => button.textContent)
    expect(labels).not.toContain('Continue without setup')
  })

  it("leaves a root session's reason to the top bar", () => {
    const container = mount(() => (
      <WorktreeStatus
        sessionId="s1"
        worktree={worktree({
          state: 'root',
          message:
            'Worktrees are on in .robi/sandbox.toml, but this workspace is not a git repository.'
        })}
        onDecided={() => {}}
      />
    ))
    expect(container.textContent).not.toContain('not a git repository')
  })
})
