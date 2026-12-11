import { createSignal } from 'solid-js'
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
    },
    feedback_new: null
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

function openMenu(container: HTMLElement): HTMLElement {
  const trigger = container.querySelector<HTMLButtonElement>('[data-testid="pull-request-chip"]')!
  trigger.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, button: 0 }))
  trigger.click()
  return document.querySelector<HTMLElement>('[data-testid="pull-request-menu"]')!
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

describe('PullRequestChip', () => {
  it('asks the forge once per session, then follows the frames', async () => {
    vi.mocked(refreshChangeRequest).mockResolvedValue(status('open'))
    vi.mocked(getChangeRequest).mockResolvedValue(status('merged'))
    const container = mount(() => <PullRequestChip sessionId="pr-1" worktree={worktree} />)
    await settle()
    const chip = container.querySelector<HTMLButtonElement>('[data-testid="pull-request-chip"]')!
    expect(chip.textContent).toContain('#42')
    expect(chip.textContent).toContain('Open')
    expect(refreshChangeRequest).toHaveBeenCalledTimes(1)

    changeRequests.bump('pr-1')
    await settle()
    expect(getChangeRequest).toHaveBeenCalledWith('pr-1')
    expect(refreshChangeRequest).toHaveBeenCalledTimes(1)
    expect(container.textContent).toContain('Merged')
  })

  it('opens a menu with the title, Feedback, and a link to the forge', async () => {
    vi.mocked(refreshChangeRequest).mockResolvedValue({ ...status('open'), feedback_new: 3 })
    const container = mount(() => <PullRequestChip sessionId="pr-4" worktree={worktree} />)
    await settle()
    const badge = container.querySelector('[data-testid="pull-request-feedback-count"]')!
    expect(badge.textContent).toBe('3')
    const menu = openMenu(container)
    await settle()
    expect(menu.textContent).toContain('ENG-1: Retry')
    expect(menu.textContent).toContain('ENG-1 into main')
    expect(menu.querySelector('[data-testid="pull-request-feedback"]')!.textContent).toContain(
      '3 new'
    )
    const link = menu.querySelector<HTMLAnchorElement>('[data-testid="pull-request-open"]')!
    expect(link.textContent).toBe('Open in GitHub')
    expect(link.href).toBe('https://github.com/acme/app/pull/42')
    expect(menu.querySelector('[data-testid="pull-request-clean-up"]')).toBeNull()
  })

  it('cleans up a merged one from the menu, and offers no Feedback', async () => {
    vi.mocked(refreshChangeRequest).mockResolvedValue(status('merged'))
    const changed: string[] = []
    const container = mount(() => (
      <PullRequestChip sessionId="pr-2" worktree={worktree} onChanged={(id) => changed.push(id)} />
    ))
    await settle()
    const menu = openMenu(container)
    await settle()
    expect(menu.querySelector('[data-testid="pull-request-feedback"]')).toBeNull()
    choose(menu.querySelector<HTMLElement>('[data-testid="pull-request-clean-up"]')!)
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

  it("never shows another chat's pull request while the new one is read", async () => {
    vi.mocked(refreshChangeRequest).mockImplementation((id: string) =>
      id === 'pr-a' ? Promise.resolve(status('open')) : new Promise(() => {})
    )
    const [session, setSession] = createSignal('pr-a')
    const container = mount(() => <PullRequestChip sessionId={session()} worktree={worktree} />)
    await settle()
    expect(container.textContent).toContain('#42')
    setSession('pr-b')
    await settle()
    expect(container.textContent).toBe('')
  })

  it('draws the last status at once on a switch back, while the read is in flight', async () => {
    vi.mocked(refreshChangeRequest).mockImplementation((id: string) =>
      Promise.resolve(id === 'pr-c' ? { ...status('open'), feedback_new: 2 } : status('merged'))
    )
    let answer: (value: ChangeRequestStatus) => void = () => {}
    vi.mocked(getChangeRequest).mockImplementation(
      () => new Promise((resolve) => (answer = resolve))
    )
    const [session, setSession] = createSignal('pr-c')
    const container = mount(() => <PullRequestChip sessionId={session()} worktree={worktree} />)
    await settle()
    setSession('pr-d')
    await settle()
    expect(container.textContent).toContain('Merged')

    setSession('pr-c')
    await settle()
    expect(getChangeRequest).toHaveBeenCalledWith('pr-c')
    const chip = container.querySelector('[data-testid="pull-request-chip"]')!
    expect(chip.textContent).toContain('Open')
    expect(chip.textContent).toContain('2')

    answer({ ...status('merged'), feedback_new: 0 })
    await settle()
    expect(container.textContent).toContain('Merged')
  })
})
