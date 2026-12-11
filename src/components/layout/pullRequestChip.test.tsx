import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { Worktree } from '../../api/sessions'

vi.mock('../../api/changeRequests', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/changeRequests')>()),
  getChangeRequest: vi.fn(),
  refreshChangeRequest: vi.fn()
}))

vi.mock('../../api/worktrees', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/worktrees')>()),
  removeWorktree: vi.fn().mockResolvedValue(undefined)
}))

import {
  getChangeRequest,
  refreshChangeRequest,
  type ChangeRequestStatus
} from '../../api/changeRequests'
import { removeWorktree } from '../../api/worktrees'
import { changeRequests } from '../../state/changeRequestStore'
import { PullRequestChip } from './PullRequestChip'

const worktree: Worktree = {
  path: '/work/app/.robi/worktrees/a',
  branch: 'ENG-1',
  base: 'abc',
  base_ref: 'origin/main',
  branch_source: 'generated',
  merge_sync: false,
  state: 'ready',
  setup_phase: null,
  message: null,
  phase_started_at: null
}

function status(state: string): ChangeRequestStatus {
  return {
    branch: 'ENG-1',
    remote: 'origin',
    forge: 'github',
    noun: 'pull request',
    host: 'github.com',
    project: 'acme/app',
    unavailable: null,
    unavailable_fix: null,
    pushed: true,
    ahead: 0,
    uncommitted: 0,
    default_target: 'main',
    draft_default: false,
    change_request: {
      forge: 'github',
      host: 'github.com',
      project: 'acme/app',
      number: 42,
      url: 'https://github.com/acme/app/pull/42',
      source_branch: 'ENG-1',
      target_branch: 'main',
      title: 'ENG-1: Retry',
      state,
      last_synced_at: null
    }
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
  for (let i = 0; i < 10; i += 1) {
    await Promise.resolve()
  }
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
})

describe('PullRequestChip', () => {
  it('asks the forge once per session, then follows the frames', async () => {
    vi.mocked(refreshChangeRequest).mockResolvedValue(status('open'))
    vi.mocked(getChangeRequest).mockResolvedValue(status('merged'))
    const container = mount(() => <PullRequestChip sessionId="pr-1" worktree={worktree} />)
    await settle()
    const link = container.querySelector<HTMLAnchorElement>('[data-testid="pull-request-chip"]')!
    expect(link.href).toBe('https://github.com/acme/app/pull/42')
    expect(link.textContent).toContain('#42')
    expect(link.textContent).toContain('Open')
    expect(refreshChangeRequest).toHaveBeenCalledTimes(1)
    expect(container.querySelector('[data-testid="pull-request-clean-up"]')).toBeNull()

    changeRequests.bump('pr-1')
    await settle()
    expect(getChangeRequest).toHaveBeenCalledWith('pr-1')
    expect(refreshChangeRequest).toHaveBeenCalledTimes(1)
    expect(container.textContent).toContain('Merged')
  })

  it('cleans up a merged one by removing the tree', async () => {
    vi.mocked(refreshChangeRequest).mockResolvedValue(status('merged'))
    const changed: string[] = []
    const container = mount(() => (
      <PullRequestChip sessionId="pr-2" worktree={worktree} onChanged={(id) => changed.push(id)} />
    ))
    await settle()
    container.querySelector<HTMLButtonElement>('[data-testid="pull-request-clean-up"]')!.click()
    await settle()
    expect(removeWorktree).toHaveBeenCalledWith('pr-2')
    expect(changed).toEqual(['pr-2'])
  })

  it('shows nothing without a pull request', async () => {
    vi.mocked(refreshChangeRequest).mockResolvedValue({ ...status('open'), change_request: null })
    const container = mount(() => <PullRequestChip sessionId="pr-3" worktree={worktree} />)
    await settle()
    expect(container.textContent).toBe('')
  })
})
