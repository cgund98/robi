import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { Worktree, WorktreeDetail } from '../../api/sessions'

vi.mock('../../api/sessions', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/sessions')>()),
  getWorktree: vi.fn()
}))

vi.mock('../../api/changeRequests', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/changeRequests')>()),
  getChangeRequest: vi.fn().mockResolvedValue(null)
}))

import { getChangeRequest, type ChangeRequestStatus } from '../../api/changeRequests'
import { getWorktree } from '../../api/sessions'
import { DeleteSessionDialog } from './DeleteSessionDialog'

const tree: Worktree = {
  path: '/work/app/.robi/worktrees/0193ab12',
  branch: 'robi/fix-login-0193ab12',
  base: '0'.repeat(40),
  base_ref: 'HEAD',
  branch_source: 'generated',
  merge_sync: false,
  state: 'ready',
  setup_phase: null,
  message: null,
  phase_started_at: null
}

function counts(commits: number, uncommitted: number): WorktreeDetail {
  return { commits, uncommitted } as WorktreeDetail
}

const mounted: (() => void)[] = []

function open(worktree: Worktree | null) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(
    render(
      () => (
        <DeleteSessionDialog
          open
          title="Fix the login form"
          sessionId="s1"
          worktree={worktree}
          running={false}
          busy={false}
          error={null}
          onCancel={() => {}}
          onDelete={() => {}}
        />
      ),
      container
    )
  )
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
})

describe('DeleteSessionDialog', () => {
  it('names an open pull request, which the delete leaves open', async () => {
    vi.mocked(getWorktree).mockResolvedValueOnce(counts(1, 0))
    vi.mocked(getChangeRequest).mockResolvedValueOnce({
      noun: 'pull request',
      change_request: { number: 123, state: 'open' }
    } as ChangeRequestStatus)
    open(tree)
    await settle()
    expect(document.body.textContent).toContain('The pull request #123 stays open.')
  })

  it('warns that uncommitted files are lost and says the branch is kept', async () => {
    vi.mocked(getWorktree).mockResolvedValueOnce(counts(2, 3))
    open(tree)
    await settle()

    const text = document.body.textContent ?? ''
    expect(text).toContain('3 uncommitted files in its worktree will be lost.')
    expect(text).toContain('robi/fix-login-0193ab12 has 2 commits and is kept')
    expect(getWorktree).toHaveBeenCalledWith('s1')
  })

  it('says the worktree and branch go when there is nothing to lose', async () => {
    vi.mocked(getWorktree).mockResolvedValueOnce(counts(0, 0))
    open(tree)
    await settle()

    const text = document.body.textContent ?? ''
    expect(text).not.toContain('will be lost')
    expect(text).toContain('Its worktree and branch robi/fix-login-0193ab12 are removed.')
  })

  it('says nothing about a worktree for a session without one', async () => {
    open({ ...tree, state: 'root' })
    open(null)
    await settle()

    expect(document.body.textContent).not.toContain('worktree')
    expect(getWorktree).not.toHaveBeenCalled()
  })
})
