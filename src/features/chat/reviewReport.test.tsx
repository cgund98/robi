import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

import type { ChatMessage } from '../../api/messages'
import { ReviewReport } from './ReviewReport'
import { reviewRefusal, reviewView } from './reviewView'
import { ToolCallCard } from './ToolCallCard'
import type { ChatToolCall } from './toolCallView'
import { turnItems } from './toolRuns'

// The link asks the API whether the path exists.
vi.mock('../editor/PathLink', () => ({
  PathLink: (props: { children: unknown }) => props.children
}))

const finding = {
  severity: 'major',
  title: 'Retry ignores cancellation',
  file: 'src/retry.rs',
  line: 88,
  detail: 'The sleep is not raced. <b>bold</b> **stars**',
  suggestion: 'Select on cancel.'
}

function review(result: Record<string, unknown> = {}, over: Partial<ChatToolCall> = {}) {
  return {
    id: 'r1',
    name: 'delegate',
    args: { mode: 'review', task: 'Review it' },
    approval_status: 'not_required',
    execution_status: 'succeeded',
    result: {
      mode: 'review',
      status: 'complete',
      answer: 'One problem.',
      target: { base: 'e517b74aaaa', head: 'h', files: 2, added: 5, removed: 1 },
      findings: [finding],
      instructions_source: 'base',
      warnings: [],
      tool_calls: 1,
      denied: [],
      ...result
    },
    subagent: {
      mode: 'review',
      description: 'Review',
      started_ms: 0,
      steps: [{ name: 'shell', target: 'git diff', status: 'ok' }]
    },
    ...over
  } as unknown as ChatToolCall
}

const mounted: (() => void)[] = []

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
})

function draw(call: ChatToolCall): HTMLElement {
  const container = document.createElement('div')
  document.body.appendChild(container)
  const view = reviewView(call)!
  mounted.push(
    render(() => <ReviewReport view={view} callId={call.id} sessionId={null} />, container)
  )
  return container
}

function row(call: ChatToolCall, phase: 'idle' | 'thinking'): string {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(
    render(
      () => <ToolCallCard call={call} phase={phase} busy={false} onDecide={() => {}} />,
      container
    )
  )
  return container.textContent ?? ''
}

describe('ReviewReport', () => {
  it('draws a collapsed row per finding and no JSON', () => {
    const card = draw(review())
    expect(card.textContent).toContain('e517b74 → working tree')
    expect(card.textContent).toContain('1 major')
    expect(card.textContent).toContain('2 files, +5 −1 · 1 command')
    expect(card.textContent).not.toContain('"severity"')
    const entry = card.querySelector<HTMLDetailsElement>('[data-testid="review-finding"]')!
    expect(entry.open).toBe(false)
    expect(entry.querySelector('summary')!.textContent).toContain('src/retry.rs:88')
    // The reviewer's text is drawn as written, never as markup.
    expect(entry.querySelector('b')).toBeNull()
    expect(entry.textContent).toContain('<b>bold</b> **stars**')
  })

  it('says there are no problems only for a finished review', () => {
    expect(draw(review({ findings: [] })).textContent).toContain('No problems found')
    const early = draw(review({ status: 'incomplete', findings: [], answer: 'Reading.' }))
    expect(early.textContent).toContain('Incomplete')
    expect(early.textContent).toContain('stopped before it finished')
    expect(early.textContent).not.toContain('No problems found')
  })

  it('shows warnings without a click', () => {
    const warning = '.pr_agent.toml is not valid TOML'
    const card = draw(review({ warnings: [warning] }))
    const line = [...card.querySelectorAll('p')].find((p) => p.textContent === warning)!
    expect(line.closest('details')).toBeNull()
  })
})

describe('a review without a report', () => {
  it('is not a report when the result has another shape', () => {
    expect(reviewView(review({ findings: 'none' }))).toBeNull()
    expect(reviewView(review({ findings: [finding, { severity: 'odd' }] }))).toBeNull()
    expect(reviewView(review({ status: 'fine' }))).toBeNull()
    expect(reviewView(review({}, { execution_status: 'failed' }))).toBeNull()
  })

  it('reads as a review while it runs and says why it did not', () => {
    const running = review({}, { execution_status: 'running', result: null })
    expect(row(running, 'thinking')).toContain('Reviewing1 command')
    const message = 'there are no changes since the base commit'
    const refused = review(
      {},
      { result: { error: 'nothing_to_review', message }, subagent: undefined }
    )
    expect(reviewRefusal(refused)).toBe(message)
    expect(row(refused, 'idle')).toContain(`Review${message}`)
  })
})

describe('a review in the transcript', () => {
  const shell = (id: string) =>
    ({ ...review(), id, name: 'shell', args: { command: 'ls' }, subagent: null }) as ChatToolCall
  const assistant = (id: string, content: string, calls: ChatToolCall[]) =>
    ({ id, role: 'assistant', content, tool_calls: calls }) as unknown as ChatMessage
  const shape = (messages: ChatMessage[], followed = false) =>
    turnItems(messages, 'idle', followed).map((item) =>
      item.kind === 'run'
        ? `${item.folded ? 'folded' : 'open'}:${item.calls.map((call) => call.id).join(',')}`
        : item.id
    )

  it('keeps its own row while the runs around it fold', () => {
    const messages = [
      assistant('a1', '', [shell('1'), review(), shell('2')]),
      assistant('a2', 'Done.', [])
    ]
    expect(shape(messages)).toEqual(['folded:1', 'review:r1', 'folded:2', 'a2'])
    expect(shape(messages.slice(0, 1))).toEqual(['open:1', 'review:r1', 'open:2'])
    expect(shape(messages.slice(0, 1), true)).toEqual(['folded:1', 'review:r1', 'folded:2'])
  })

  it('stays in the run until it has a report', () => {
    const failed = review({}, { execution_status: 'failed', result: null })
    expect(shape([assistant('a1', '', [shell('1'), failed])])).toEqual(['open:1,r1'])
  })
})
