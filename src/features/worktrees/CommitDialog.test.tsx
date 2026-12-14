import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../api/worktrees', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/worktrees')>()),
  previewCommit: vi.fn(),
  draftCommitMessage: vi.fn(),
  commitChanges: vi.fn(),
  squashWorktree: vi.fn(),
  askAgentToFixHooks: vi.fn()
}))

import {
  askAgentToFixHooks,
  commitChanges,
  draftCommitMessage,
  previewCommit,
  squashWorktree,
  type CommitPreview,
  type CommitResult
} from '../../api/worktrees'
import type { WorktreeDetail } from '../../api/sessions'
import { CommitDialog, commitLabel } from './CommitDialog'

function preview(patch: Partial<CommitPreview> = {}): CommitPreview {
  return {
    branch: 'robi/fix-login',
    files: [
      { path: 'src/a.ts', status: 'modified' },
      { path: 'src/b.ts', status: 'untracked' }
    ],
    insertions: 4,
    deletions: 1,
    commit_style: 'stack',
    commits: [],
    head_message: null,
    first_message: null,
    hooks: [],
    hooks_approved: true,
    undo_available: false,
    blocked: null,
    ...patch
  }
}

function result(patch: Partial<CommitResult>): CommitResult {
  return {
    status: 'committed',
    commit: 'abc1234',
    hooks: [],
    output: null,
    worktree: {} as WorktreeDetail,
    ...patch
  }
}

const mounted: (() => void)[] = []

function mount(view: () => unknown) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(render(view as never, container))
}

async function settle() {
  for (let i = 0; i < 12; i += 1) {
    await Promise.resolve()
  }
}

function byTestId<T extends HTMLElement>(id: string): T | null {
  return document.querySelector<T>(`[data-testid="${id}"]`)
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  vi.mocked(previewCommit).mockReset()
  vi.mocked(draftCommitMessage).mockReset()
  vi.mocked(commitChanges).mockReset()
  vi.mocked(squashWorktree).mockReset()
  vi.mocked(askAgentToFixHooks).mockReset()
  localStorage.removeItem('robi.squash.keepMessage')
})

describe('commitLabel', () => {
  it('counts files, and says when the commit folds in', () => {
    expect(commitLabel(preview(), 'commit', 2)).toBe('Commit 2 files')
    expect(
      commitLabel(
        preview({ commit_style: 'single', commits: [{ sha: 'a', subject: 'One' }] }),
        'commit',
        1
      )
    ).toBe('Fold 1 file into the commit')
    expect(
      commitLabel(
        preview({
          commits: [
            { sha: 'a', subject: 'One' },
            { sha: 'b', subject: 'Two' }
          ]
        }),
        'squash',
        0
      )
    ).toBe('Squash 2 commits')
  })
})

describe('CommitDialog', () => {
  it('offers "Then push", remembered per mode, and says so once committed', async () => {
    localStorage.setItem('robi.nextStep.squash.push', '1')
    localStorage.removeItem('robi.nextStep.commit.push')
    vi.mocked(previewCommit).mockResolvedValue(preview())
    vi.mocked(draftCommitMessage).mockResolvedValue('Fix the login form')
    vi.mocked(commitChanges).mockResolvedValue(result({}))
    const committed: boolean[] = []
    mount(() => (
      <CommitDialog
        sessionId="s1"
        mode="commit"
        offerPush
        onClose={() => {}}
        onChanged={() => {}}
        onCommitted={(pushNext) => committed.push(pushNext)}
      />
    ))
    await settle()
    const box = byTestId<HTMLInputElement>('commit-push-next')!
    // The squash's choice is its own.
    expect(box.checked).toBe(false)
    box.click()
    expect(localStorage.getItem('robi.nextStep.commit.push')).toBe('1')
    byTestId<HTMLButtonElement>('commit-submit')!.click()
    await settle()
    expect(committed).toEqual([true])
    localStorage.removeItem('robi.nextStep.squash.push')
    localStorage.removeItem('robi.nextStep.commit.push')
  })

  it('shows a spinner while it reads, and none of "Then push" unless offered', async () => {
    vi.mocked(previewCommit).mockReturnValue(new Promise(() => {}))
    mount(() => (
      <CommitDialog sessionId="s1" mode="commit" onClose={() => {}} onChanged={() => {}} />
    ))
    await settle()
    const reading = byTestId('commit-reading')!
    expect(reading.textContent).toContain('Reading the changes…')
    expect(reading.querySelector('[data-testid="spinner"]')).not.toBeNull()
    expect(byTestId('commit-push-next')).toBeNull()
  })

  it('fills the draft, commits only the checked files, and closes', async () => {
    vi.mocked(previewCommit).mockResolvedValue(preview())
    vi.mocked(draftCommitMessage).mockResolvedValue('Fix the login form')
    vi.mocked(commitChanges).mockResolvedValue(result({}))
    const closed: string[] = []
    const changed: string[] = []
    mount(() => (
      <CommitDialog
        sessionId="s1"
        mode="commit"
        onClose={() => closed.push('closed')}
        onChanged={(id) => changed.push(id)}
      />
    ))
    await settle()
    const message = byTestId<HTMLTextAreaElement>('commit-message')!
    expect(message.value).toBe('Fix the login form')

    const box = document.querySelector<HTMLInputElement>('input[aria-label="src/b.ts"]')!
    box.click()
    await settle()
    byTestId<HTMLButtonElement>('commit-submit')!.click()
    await settle()
    expect(commitChanges).toHaveBeenCalledWith('s1', {
      message: 'Fix the login form',
      paths: ['src/a.ts'],
      hooks: 'run',
      approveHooks: false
    })
    expect(changed).toEqual(['s1'])
    expect(closed).toEqual(['closed'])
  })

  it('keeps what the user typed when the draft arrives late', async () => {
    vi.mocked(previewCommit).mockResolvedValue(preview())
    let answer: (text: string) => void = () => {}
    vi.mocked(draftCommitMessage).mockReturnValue(
      new Promise((resolve) => {
        answer = resolve
      })
    )
    mount(() => (
      <CommitDialog sessionId="s1" mode="commit" onClose={() => {}} onChanged={() => {}} />
    ))
    await settle()
    const message = byTestId<HTMLTextAreaElement>('commit-message')!
    message.value = 'My own words'
    message.dispatchEvent(new InputEvent('input', { bubbles: true }))
    answer('A model draft')
    await settle()
    expect(message.value).toBe('My own words')
  })

  it('asks to approve hooks, then approves and commits', async () => {
    vi.mocked(previewCommit).mockResolvedValue(
      preview({ hooks: ['pre-commit'], hooks_approved: false })
    )
    vi.mocked(draftCommitMessage).mockResolvedValue('Fix it')
    vi.mocked(commitChanges)
      .mockResolvedValueOnce(result({ status: 'hooks_need_approval', hooks: ['pre-commit'] }))
      .mockResolvedValueOnce(result({}))
    mount(() => (
      <CommitDialog sessionId="s1" mode="commit" onClose={() => {}} onChanged={() => {}} />
    ))
    await settle()
    byTestId<HTMLButtonElement>('commit-submit')!.click()
    await settle()
    expect(byTestId('commit-approve-hooks')?.textContent).toContain('pre-commit')
    byTestId<HTMLButtonElement>('commit-approve')!.click()
    await settle()
    expect(vi.mocked(commitChanges).mock.calls[1][1]).toMatchObject({
      hooks: 'run',
      approveHooks: true
    })
  })

  it('shows a hook refusal with the ways forward', async () => {
    vi.mocked(previewCommit).mockResolvedValue(preview({ hooks: ['pre-commit'] }))
    vi.mocked(draftCommitMessage).mockResolvedValue('Fix it')
    vi.mocked(commitChanges)
      .mockResolvedValueOnce(result({ status: 'refused', output: 'lint: a.ts is wrong' }))
      .mockResolvedValueOnce(result({}))
    vi.mocked(askAgentToFixHooks).mockResolvedValue(undefined)
    mount(() => (
      <CommitDialog sessionId="s1" mode="commit" onClose={() => {}} onChanged={() => {}} />
    ))
    await settle()
    byTestId<HTMLButtonElement>('commit-submit')!.click()
    await settle()
    expect(byTestId('commit-refused')?.textContent).toContain('lint: a.ts is wrong')
    byTestId<HTMLButtonElement>('commit-ask-agent')!.click()
    await settle()
    expect(askAgentToFixHooks).toHaveBeenCalledWith('s1')
    byTestId<HTMLButtonElement>('commit-skip-hooks')!.click()
    await settle()
    expect(vi.mocked(commitChanges).mock.calls[1][1]).toMatchObject({ hooks: 'skip' })
  })

  it('squashes the listed commits, optionally with the uncommitted files', async () => {
    vi.mocked(previewCommit).mockResolvedValue(
      preview({
        commits: [
          { sha: 'aaaaaaa1', subject: 'One' },
          { sha: 'bbbbbbb2', subject: 'Two' }
        ]
      })
    )
    vi.mocked(draftCommitMessage).mockResolvedValue('Both')
    vi.mocked(squashWorktree).mockResolvedValue(result({}))
    mount(() => (
      <CommitDialog sessionId="s1" mode="squash" onClose={() => {}} onChanged={() => {}} />
    ))
    await settle()
    expect(byTestId('squash-commits')?.textContent).toContain('aaaaaaa One')
    byTestId<HTMLInputElement>('squash-include')!.click()
    await settle()
    byTestId<HTMLButtonElement>('commit-submit')!.click()
    await settle()
    expect(squashWorktree).toHaveBeenCalledWith('s1', {
      message: 'Both',
      includeUncommitted: true,
      hooks: 'run',
      approveHooks: false
    })
  })

  const stack = () =>
    preview({
      commits: [
        { sha: 'aaaaaaa1', subject: 'One' },
        { sha: 'bbbbbbb2', subject: 'Address comments' }
      ],
      first_message: 'One\n\nWhy it was done.'
    })

  it('squashes with the original message when asked, and remembers the choice', async () => {
    vi.mocked(previewCommit).mockResolvedValue(stack())
    vi.mocked(draftCommitMessage).mockResolvedValue('A draft')
    vi.mocked(squashWorktree).mockResolvedValue(result({}))
    mount(() => (
      <CommitDialog sessionId="s1" mode="squash" onClose={() => {}} onChanged={() => {}} />
    ))
    await settle()
    const message = byTestId<HTMLTextAreaElement>('commit-message')!
    expect(message.value).toBe('A draft')

    byTestId<HTMLInputElement>('squash-keep-message')!.click()
    expect(byTestId('commit-message')).toBeNull()
    expect(byTestId('commit-redraft')).toBeNull()
    expect(localStorage.getItem('robi.squash.keepMessage')).toBe('1')

    byTestId<HTMLButtonElement>('commit-submit')!.click()
    await settle()
    expect(vi.mocked(squashWorktree).mock.calls[0]![1].message).toBe('One\n\nWhy it was done.')
  })

  it('asks for no draft while the original message is kept, and for one after', async () => {
    localStorage.setItem('robi.squash.keepMessage', '1')
    vi.mocked(previewCommit).mockResolvedValue(stack())
    vi.mocked(draftCommitMessage).mockResolvedValue('A draft')
    mount(() => (
      <CommitDialog sessionId="s1" mode="squash" onClose={() => {}} onChanged={() => {}} />
    ))
    await settle()
    expect(byTestId('commit-message')).toBeNull()
    byTestId<HTMLInputElement>('squash-include')!.click()
    await settle()
    expect(draftCommitMessage).not.toHaveBeenCalled()

    byTestId<HTMLInputElement>('squash-keep-message')!.click()
    await settle()
    expect(draftCommitMessage).toHaveBeenCalledTimes(1)
    expect(byTestId<HTMLTextAreaElement>('commit-message')!.value).toBe('A draft')
  })

  it('puts back what the user typed when the original message is turned off', async () => {
    vi.mocked(previewCommit).mockResolvedValue(stack())
    vi.mocked(draftCommitMessage).mockResolvedValue('A draft')
    mount(() => (
      <CommitDialog sessionId="s1" mode="squash" onClose={() => {}} onChanged={() => {}} />
    ))
    await settle()
    const message = byTestId<HTMLTextAreaElement>('commit-message')!
    message.value = 'My own words'
    message.dispatchEvent(new InputEvent('input', { bubbles: true }))
    const keep = byTestId<HTMLInputElement>('squash-keep-message')!
    keep.click()
    expect(byTestId('commit-message')).toBeNull()
    keep.click()
    await settle()
    expect(byTestId<HTMLTextAreaElement>('commit-message')!.value).toBe('My own words')
  })

  it('leaves a commit alone when the squash keeps its message', async () => {
    localStorage.setItem('robi.squash.keepMessage', '1')
    vi.mocked(previewCommit).mockResolvedValue(stack())
    vi.mocked(draftCommitMessage).mockResolvedValue('A draft')
    mount(() => (
      <CommitDialog sessionId="s1" mode="commit" onClose={() => {}} onChanged={() => {}} />
    ))
    await settle()
    expect(byTestId('squash-keep-message')).toBeNull()
    expect(byTestId<HTMLTextAreaElement>('commit-message')!.value).toBe('A draft')
  })
})
