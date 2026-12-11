import { render } from 'solid-js/web'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { Worktree } from '../../api/sessions'
import type { MergePreview, MergeStatus } from '../../api/worktrees'

vi.mock('../../api/worktrees', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/worktrees')>()),
  previewMerge: vi.fn(),
  continueMerge: vi.fn(),
  abortMerge: vi.fn(),
  takeMergeSide: vi.fn(),
  askAgentToMerge: vi.fn()
}))

import {
  abortMerge,
  askAgentToMerge,
  continueMerge,
  previewMerge,
  takeMergeSide
} from '../../api/worktrees'
import { patchWorktrees, worktrees } from '../../state/worktreeStore'
import { WorktreeStatus } from './WorktreeStatus'

function worktree(patch: Partial<Worktree> = {}): Worktree {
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
    merge_target: 'main',
    ...patch
  }
}

function withStatus(merge: MergeStatus): MergePreview {
  return { merge } as MergePreview
}

const mounted: (() => void)[] = []
let changed: string[] = []

function mount(tree: Worktree) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(
    render(
      () => <WorktreeStatus sessionId="s1" worktree={tree} onDecided={(id) => changed.push(id)} />,
      container
    )
  )
  return container
}

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await Promise.resolve()
  }
}

function button(root: ParentNode, label: string): HTMLButtonElement | undefined {
  return [...root.querySelectorAll<HTMLButtonElement>('button')].find(
    (item) => item.textContent?.trim() === label
  )
}

const writeText = vi.fn(() => Promise.resolve())

beforeEach(() => {
  changed = []
  vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } })
})

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  vi.unstubAllGlobals()
  writeText.mockClear()
  for (const mock of [previewMerge, continueMerge, abortMerge, takeMergeSide, askAgentToMerge]) {
    vi.mocked(mock).mockReset()
  }
  patchWorktrees({ landed: {}, ticks: {}, merges: {}, conflictSessionId: null })
})

describe('MergeCard', () => {
  it('shows nothing without a merge running', () => {
    const container = mount(worktree({ merge_target: null }))
    expect(container.querySelector('[data-testid^="merge-"]')).toBeNull()
    expect(previewMerge).not.toHaveBeenCalled()
  })

  it('sums the conflict in the card, and solves it file by file in the panel', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      withStatus({
        status: 'conflicted',
        files: ['src/login.ts', 'pnpm-lock.yaml'],
        rebase_step: 2,
        rebase_total: 5
      })
    )
    vi.mocked(takeMergeSide).mockResolvedValue({ status: 'conflicted', files: ['src/login.ts'] })
    const container = mount(worktree())
    await settle()
    expect(previewMerge).toHaveBeenCalledWith('s1', { target: 'main' })
    const card = container.querySelector<HTMLElement>('[data-testid="merge-conflict"]')!
    expect(card.textContent).toContain('Merge conflict · commit 2 of 5')
    expect(card.textContent).toContain('2 files conflict merging into main')
    expect(button(card, 'Continue')).toBeDefined()
    expect(button(card, 'Abort')).toBeDefined()
    // The store marks it for the branch chip, without opening the panel.
    expect(worktrees.merges.s1?.status).toBe('conflicted')
    expect(document.querySelector('[data-testid="conflict-panel"]')).toBeNull()

    button(card, 'Solve conflict…')!.click()
    await settle()
    const panel = document.querySelector<HTMLElement>('[data-testid="conflict-panel"]')!
    expect(panel.textContent).toContain('Commit 2 of 5')
    expect(panel.textContent).toContain('/work/app/.robi/worktrees/0193ab12')
    expect(panel.querySelector('[data-testid="conflict-progress"]')!.textContent).toBe(
      '0 of 2 resolved'
    )
    const lock = [...panel.querySelectorAll('li')].find((row) =>
      row.textContent?.includes('pnpm-lock.yaml')
    )!
    button(lock, "Keep the target's")!.click()
    await settle()
    expect(takeMergeSide).toHaveBeenCalledWith('s1', 'pnpm-lock.yaml', 'target')
    expect(changed).toEqual(['s1'])
    // Kept by side: still listed, as resolved.
    expect(panel.querySelector('[data-testid="conflict-progress"]')!.textContent).toBe(
      '1 of 2 resolved'
    )
    const resolved = [...panel.querySelectorAll('li')].find((row) =>
      row.textContent?.includes('pnpm-lock.yaml')
    )!
    expect(resolved.hasAttribute('data-resolved')).toBe(true)
    expect(button(resolved, "Keep the target's")).toBeUndefined()

    button(panel, 'Copy path')!.click()
    expect(writeText).toHaveBeenCalledWith('/work/app/.robi/worktrees/0193ab12')
  })

  it('keeps one side for every file, and closes once the sync finishes', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      withStatus({ status: 'conflicted', files: ['a.ts', 'b.ts'] })
    )
    vi.mocked(takeMergeSide)
      .mockResolvedValueOnce({ status: 'conflicted', files: ['b.ts'] })
      .mockResolvedValueOnce({ status: 'conflicted', files: [] })
    vi.mocked(continueMerge).mockResolvedValue({ status: 'synced', files: [], already: false })
    mount(worktree({ merge_sync: true }))
    await settle()
    worktrees.openConflicts('s1')
    await settle()
    const panel = document.querySelector<HTMLElement>('[data-testid="conflict-panel"]')!
    expect(panel.textContent).toContain('Sync conflict')
    panel.querySelector<HTMLButtonElement>('[data-testid="conflict-all-session"]')!.click()
    await settle()
    expect(vi.mocked(takeMergeSide).mock.calls).toEqual([
      ['s1', 'a.ts', 'session'],
      ['s1', 'b.ts', 'session']
    ])
    expect(panel.querySelector('[data-testid="conflict-progress"]')!.textContent).toBe(
      '2 of 2 resolved'
    )
    panel.querySelector<HTMLButtonElement>('[data-testid="conflict-continue"]')!.click()
    await settle()
    expect(continueMerge).toHaveBeenCalledWith('s1', false)
    expect(document.querySelector('[data-testid="conflict-panel"]')).toBeNull()
    expect(worktrees.conflictSessionId).toBeNull()
  })

  it('starts a new count when the rebase stops on a later commit', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      withStatus({ status: 'conflicted', files: ['a.ts'], rebase_step: 1, rebase_total: 3 })
    )
    vi.mocked(takeMergeSide).mockResolvedValue({ status: 'conflicted', files: [] })
    vi.mocked(continueMerge).mockResolvedValue({
      status: 'conflicted',
      files: ['c.ts'],
      rebase_step: 2,
      rebase_total: 3
    })
    mount(worktree({ merge_sync: true }))
    await settle()
    worktrees.openConflicts('s1')
    await settle()
    const panel = document.querySelector<HTMLElement>('[data-testid="conflict-panel"]')!
    button(panel, "Keep the base's")!.click()
    await settle()
    expect(panel.querySelector('[data-testid="conflict-progress"]')!.textContent).toBe(
      '1 of 1 resolved'
    )
    panel.querySelector<HTMLButtonElement>('[data-testid="conflict-continue"]')!.click()
    await settle()
    expect(panel.textContent).toContain('Commit 2 of 3')
    expect(panel.querySelector('[data-testid="conflict-progress"]')!.textContent).toBe(
      '0 of 1 resolved'
    )
    expect(panel.textContent).not.toContain('a.ts')
  })

  it('asks the agent to resolve from the panel, then says to continue', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      withStatus({ status: 'conflicted', files: ['src/login.ts'] })
    )
    vi.mocked(askAgentToMerge).mockResolvedValue()
    mount(worktree())
    await settle()
    worktrees.openConflicts('s1')
    await settle()
    document.querySelector<HTMLButtonElement>('[data-testid="conflict-ask"]')!.click()
    await settle()
    expect(askAgentToMerge).toHaveBeenCalledWith('s1', 'resolve')
    expect(document.querySelector('[data-testid="conflict-asked"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="merge-asked"]')).not.toBeNull()
  })

  it('shows a refusal inline', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      withStatus({ status: 'conflicted', files: ['src/login.ts'] })
    )
    vi.mocked(continueMerge).mockRejectedValue(new Error('src/login.ts still has markers'))
    const container = mount(worktree())
    await settle()
    button(container, 'Continue')!.click()
    await settle()
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(
      'src/login.ts still has markers'
    )
  })

  it('offers fix, land anyway, and abort for a failed check', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      withStatus({
        status: 'check_failed',
        files: [],
        message: '`cargo test` exited with 101\n\ntest login ... FAILED'
      })
    )
    vi.mocked(continueMerge).mockResolvedValue({
      status: 'merged',
      files: [],
      target: 'main',
      commit: '4f1c2ab9e0',
      push_command: 'git push -u origin main'
    })
    const container = mount(worktree())
    await settle()
    const card = container.querySelector<HTMLElement>('[data-testid="merge-check-failed"]')!
    expect(card.querySelector('pre')?.textContent).toContain('test login ... FAILED')
    expect(button(card, 'Ask the agent to fix')).toBeDefined()
    expect(button(card, 'Continue')).toBeDefined()
    expect(button(card, 'Abort')).toBeDefined()
    button(card, 'Land anyway')!.click()
    await settle()
    expect(continueMerge).toHaveBeenCalledWith('s1', true)
    expect(worktrees.landed['s1']?.commit).toBe('4f1c2ab9e0')
  })

  it('names the host files that block landing', async () => {
    vi.mocked(previewMerge).mockResolvedValue(
      withStatus({
        status: 'host_blocked',
        files: ['README.md'],
        message: 'The main checkout has uncommitted changes the merge touches'
      })
    )
    vi.mocked(abortMerge).mockResolvedValue({ status: 'idle', files: [] })
    const container = mount(worktree())
    await settle()
    const card = container.querySelector<HTMLElement>('[data-testid="merge-host-blocked"]')!
    expect(card.textContent).toContain('README.md')
    expect(button(card, 'Continue')).toBeDefined()
    button(card, 'Abort')!.click()
    await settle()
    expect(abortMerge).toHaveBeenCalledWith('s1')
  })

  it('lands an integrated merge on continue', async () => {
    vi.mocked(previewMerge).mockResolvedValue(withStatus({ status: 'integrated', files: [] }))
    vi.mocked(continueMerge).mockResolvedValue({ status: 'merged', files: [], target: 'main' })
    const container = mount(worktree())
    await settle()
    const card = container.querySelector<HTMLElement>('[data-testid="merge-integrated"]')!
    expect(button(card, 'Abort')).toBeDefined()
    button(card, 'Continue')!.click()
    await settle()
    expect(continueMerge).toHaveBeenCalledWith('s1', false)
  })

  it('keeps a landed merge on screen with its push command until dismissed', () => {
    patchWorktrees({
      landed: {
        s1: {
          status: 'merged',
          files: [],
          target: 'feature/ENG-123',
          commit: '4f1c2ab9e0',
          push_command: 'git push -u origin feature/ENG-123'
        }
      }
    })
    const container = mount(worktree({ merge_target: null, state: 'merged' }))
    const card = container.querySelector<HTMLElement>('[data-testid="merge-landed"]')!
    expect(card.textContent).toContain('Merged into feature/ENG-123 at 4f1c2ab')
    expect(card.textContent).toContain('git push -u origin feature/ENG-123')
    button(card, 'Dismiss')!.click()
    expect(worktrees.landed['s1']).toBeUndefined()
  })
})
