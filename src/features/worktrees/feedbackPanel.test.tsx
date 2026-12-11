import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../api/changeRequests', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/changeRequests')>()),
  getFeedback: vi.fn(),
  sendFeedback: vi.fn(),
  dismissFeedback: vi.fn(),
  pushBranch: vi.fn()
}))

import {
  dismissFeedback,
  getFeedback,
  pushBranch,
  sendFeedback,
  type ChangeRequestStatus,
  type Feedback,
  type FeedbackItem
} from '../../api/changeRequests'
import { readComposerDraft, writeComposerDraft } from '../../state/composerDrafts'
import { FeedbackPanel, groups, quote } from './FeedbackPanel'

function item(overrides: Partial<FeedbackItem>): FeedbackItem {
  return {
    id: 'x',
    kind: 'review_thread',
    author: 'reviewer1',
    body: 'This backoff never caps.',
    path: 'src/retry.rs',
    start_line: 40,
    line: 52,
    diff_hunk: '@@ -38,6 +38,12 @@',
    resolved: false,
    outdated: false,
    check_name: null,
    check_status: null,
    has_log: false,
    url: 'https://github.com/acme/app/pull/42#r1',
    updated_at: '2026-12-09T10:00:00Z',
    disposition: null,
    new: true,
    ...overrides
  }
}

const view: Feedback = {
  number: 42,
  title: 'ENG-1: Retry',
  url: 'https://github.com/acme/app/pull/42',
  new_count: 4,
  items: [
    item({ id: 'PRRT_a' }),
    item({
      id: 'review:9',
      kind: 'review',
      path: null,
      start_line: null,
      line: null,
      diff_hunk: null
    }),
    item({
      id: 'comment:1',
      kind: 'comment',
      path: null,
      start_line: null,
      line: null,
      diff_hunk: null
    }),
    item({
      id: 'check:5',
      kind: 'check',
      author: 'github-actions',
      path: null,
      check_name: 'clippy',
      check_status: 'failure',
      has_log: true,
      diff_hunk: null
    }),
    item({ id: 'PRRT_old', resolved: true, new: false })
  ]
}

const status = {
  branch: 'ENG-1',
  remote: 'origin',
  uncommitted: 0,
  ahead: 1
} as unknown as ChangeRequestStatus

const mounted: (() => void)[] = []

async function settle() {
  for (let i = 0; i < 12; i += 1) {
    await Promise.resolve()
  }
}

let nextSession = 0

/** Each test its own session, so the panel's per-session memory starts empty. */
function mount(onClose = vi.fn(), onCount = vi.fn()) {
  const sessionId = `s${++nextSession}`
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(
    render(
      () => (
        <FeedbackPanel sessionId={sessionId} status={status} onClose={onClose} onCount={onCount} />
      ),
      container
    )
  )
  return { onClose, onCount, sessionId }
}

function boxes(): HTMLInputElement[] {
  return [
    ...document.querySelectorAll<HTMLInputElement>(
      '[data-testid="feedback-panel"] input[type="checkbox"]'
    )
  ]
}

/** A promise the test settles. */
function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (err: unknown) => void
  const promise = new Promise<T>((yes, no) => {
    resolve = yes
    reject = no
  })
  return { promise, resolve, reject }
}

function find(id: string): HTMLButtonElement {
  return document.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  vi.mocked(sendFeedback).mockReset()
  vi.mocked(dismissFeedback).mockReset()
})

describe('feedback helpers', () => {
  it('groups by file, then the conversation, then checks', () => {
    const titles = groups(view.items.filter((entry) => entry.new)).map((group) => group.title)
    expect(titles).toEqual(['src/retry.rs', 'Conversation', 'Checks'])
  })

  it('quotes an item with who said it and where', () => {
    expect(quote(item({ body: 'One.\nTwo.' }))).toBe(
      '> reviewer1 on src/retry.rs:40-52:\n> One.\n> Two.'
    )
  })
})

describe('FeedbackPanel', () => {
  it('ticks only the review comments, and sends the ticked ones', async () => {
    vi.mocked(getFeedback).mockResolvedValue(view)
    const sending = deferred<Feedback>()
    vi.mocked(sendFeedback).mockReturnValue(sending.promise)
    const { onClose, onCount, sessionId } = mount()
    await settle()
    // Four new items show; the resolved one waits under Earlier.
    expect(document.body.textContent).toContain('Earlier (1)')
    expect(boxes()).toHaveLength(4)
    expect(boxes().map((box) => box.checked)).toEqual([true, true, false, false])
    const address = find('feedback-address')
    expect(address.textContent).toBe('Address selected (2)')
    boxes()[3]!.click()
    await settle()
    expect(address.textContent).toBe('Address selected (3)')
    address.click()
    // Closed and counted down before the server answers.
    expect(onClose).toHaveBeenCalled()
    expect(onCount).toHaveBeenLastCalledWith(1)
    expect(sendFeedback).toHaveBeenCalledWith(sessionId, ['PRRT_a', 'review:9', 'check:5'])
    sending.resolve({ ...view, new_count: 1 })
    await settle()
  })

  it('dismisses at once and puts the item back when refused', async () => {
    vi.mocked(getFeedback).mockResolvedValue(view)
    const refused = deferred<Feedback>()
    vi.mocked(dismissFeedback).mockReturnValue(refused.promise)
    const { onCount, sessionId } = mount()
    await settle()
    document.querySelectorAll<HTMLButtonElement>('[data-testid="feedback-dismiss"]')[0]!.click()
    await settle()
    // Gone from the new items before the server answers.
    expect(dismissFeedback).toHaveBeenCalledWith(sessionId, ['PRRT_a'])
    expect(document.body.textContent).toContain('Earlier (2)')
    expect(find('feedback-address').textContent).toBe('Address selected (1)')
    expect(onCount).toHaveBeenLastCalledWith(3)

    refused.reject(new Error('GitHub refused'))
    await settle()
    expect(document.body.textContent).toContain('Earlier (1)')
    expect(document.body.textContent).toContain('GitHub refused')
    expect(onCount).toHaveBeenLastCalledWith(4)
  })

  it('draws the last read at once on reopen', async () => {
    vi.mocked(getFeedback).mockResolvedValue(view)
    const { sessionId } = mount()
    await settle()
    mounted.splice(0).forEach((dispose) => dispose())
    document.body.innerHTML = ''
    vi.mocked(getFeedback).mockReturnValue(new Promise(() => {}))
    const container = document.createElement('div')
    document.body.appendChild(container)
    mounted.push(
      render(
        () => <FeedbackPanel sessionId={sessionId} status={status} onClose={vi.fn()} />,
        container
      )
    )
    expect(boxes()).toHaveLength(4)
    expect(document.body.textContent).not.toContain('Reading the pull request')
  })

  it('pushes when there is nothing to commit', async () => {
    vi.mocked(getFeedback).mockResolvedValue(view)
    vi.mocked(pushBranch).mockResolvedValue({ pushed: true, needs_force: false } as never)
    const { sessionId } = mount()
    await settle()
    const ship = find('feedback-ship')
    expect(ship.textContent).toBe('Push')
    ship.click()
    await settle()
    expect(pushBranch).toHaveBeenCalledWith(sessionId)
  })

  it('quotes an item into the composer', async () => {
    vi.mocked(getFeedback).mockResolvedValue(view)
    const { onClose, sessionId } = mount()
    writeComposerDraft(sessionId, 'Also:')
    await settle()
    const quoteButton = [...document.querySelectorAll<HTMLButtonElement>('button')].find(
      (button) => button.textContent === 'Quote'
    )!
    quoteButton.click()
    expect(readComposerDraft(sessionId)).toBe(
      'Also:\n\n> reviewer1 on src/retry.rs:40-52:\n> This backoff never caps.\n\n'
    )
    expect(onClose).toHaveBeenCalled()
    writeComposerDraft(sessionId, '')
  })

  it('keeps the ticks for the session across a close, and only for it', async () => {
    vi.mocked(getFeedback).mockResolvedValue(view)
    const { sessionId } = mount()
    await settle()
    boxes()[0]!.click()
    boxes()[3]!.click()
    await settle()
    expect(boxes().map((box) => box.checked)).toEqual([false, true, false, true])
    mounted.splice(0).forEach((dispose) => dispose())
    document.body.innerHTML = ''

    // Reopened: the same ticks, before and after the read behind it.
    const container = document.createElement('div')
    document.body.appendChild(container)
    mounted.push(
      render(
        () => <FeedbackPanel sessionId={sessionId} status={status} onClose={vi.fn()} />,
        container
      )
    )
    expect(boxes().map((box) => box.checked)).toEqual([false, true, false, true])
    await settle()
    expect(boxes().map((box) => box.checked)).toEqual([false, true, false, true])
    mounted.splice(0).forEach((dispose) => dispose())
    document.body.innerHTML = ''

    // Another session starts from nothing: no items until its own read, then
    // its own defaults.
    vi.mocked(getFeedback).mockReturnValue(new Promise(() => {}))
    mount()
    expect(boxes()).toHaveLength(0)
    expect(document.body.textContent).toContain('Reading the pull request')
  })
})
