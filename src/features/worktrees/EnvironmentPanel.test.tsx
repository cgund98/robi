import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { Worktree, WorktreeDetail } from '../../api/sessions'

vi.mock('../../api/sessions', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/sessions')>()),
  getWorktree: vi.fn()
}))

import { getWorktree } from '../../api/sessions'
import { EnvironmentPanel } from './EnvironmentPanel'

let dispose: (() => void) | undefined

afterEach(() => {
  dispose?.()
  dispose = undefined
  document.body.innerHTML = ''
  vi.mocked(getWorktree).mockReset()
})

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

async function settle() {
  for (let i = 0; i < 5; i += 1) {
    await Promise.resolve()
  }
}

function open(props: {
  worktree: Worktree | null
  sandbox: { mechanism: string | null; source: string } | null
}) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  dispose = render(
    () => (
      <EnvironmentPanel
        sessionId="s1"
        worktree={props.worktree}
        sandbox={props.sandbox}
        onClose={() => {}}
      />
    ),
    container
  )
  return document.querySelector<HTMLElement>('[data-testid="environment-panel"]')!
}

describe('EnvironmentPanel', () => {
  it('shows the sandbox first, then the worktree in full', async () => {
    vi.mocked(getWorktree).mockResolvedValue(detail)
    const panel = open({
      worktree: worktree(),
      sandbox: { mechanism: 'microvm', source: 'override' }
    })
    await settle()
    const sandbox = panel.querySelector('[data-testid="environment-sandbox"]')!
    expect(sandbox.textContent).toContain('MicroVM')
    expect(sandbox.textContent).toContain('Chosen when this chat was created.')
    const text = panel.textContent ?? ''
    expect(text.indexOf('Sandbox')).toBeLessThan(text.indexOf('Branch'))
    expect(text).toContain('Ready')
    expect(text).toContain('/work/app/.robi/worktrees/0193ab12')
    expect(text).toContain('origin/main @ abcdef01')
    expect(text).toContain('2 commits on the branch, 1 uncommitted file')
    expect(text).toContain('0193ab12.log')
    const copies = [...panel.querySelectorAll('[aria-label^="Copy"]')].map((button) =>
      button.getAttribute('aria-label')
    )
    expect(copies).toEqual(['Copy branch', 'Copy path', 'Copy base commit', 'Copy setup log'])
  })

  it('says Default while the chat has no sandbox stored', () => {
    const panel = open({ worktree: worktree({ state: 'merged' }), sandbox: null })
    const sandbox = panel.querySelector('[data-testid="environment-sandbox"]')!
    expect(sandbox.textContent).toContain('Default')
    expect(sandbox.textContent).toContain('The first sandboxed command decides')
    // A merged tree is gone from disk: no path, and no detail read.
    expect(panel.textContent).not.toContain('/work/app/.robi/worktrees/0193ab12')
    expect(getWorktree).not.toHaveBeenCalled()
  })

  it('says a chat in the workspace root has no worktree', () => {
    const panel = open({
      worktree: worktree({ state: 'root', message: 'Not a git repository.' }),
      sandbox: { mechanism: 'os', source: 'default' }
    })
    const text = panel.textContent ?? ''
    expect(text).toContain('OS')
    expect(text).toContain('Worktree')
    expect(text).toContain('None')
    expect(text).toContain('Not a git repository.')
    expect(text).not.toContain('Branch')
    expect(getWorktree).not.toHaveBeenCalled()
  })
})
