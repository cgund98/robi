import { render } from 'solid-js/web'
import { afterEach, describe, expect, it } from 'vitest'

import { clearLiveOutput, noteToolOutput } from './liveOutput'
import { ToolCallCard } from './ToolCallCard'
import type { ChatToolCall } from './toolCallView'

function shellCall(patch: Partial<ChatToolCall> = {}): ChatToolCall {
  return {
    id: 'call-live',
    name: 'shell',
    args: { command: 'cargo build' },
    approval_status: 'approved',
    execution_status: 'running',
    ...patch
  }
}

let dispose: (() => void) | undefined

function mount(call: ChatToolCall) {
  const root = document.createElement('div')
  document.body.append(root)
  dispose = render(
    () => <ToolCallCard call={call} phase="thinking" busy={false} onDecide={() => {}} />,
    root
  )
  return root
}

afterEach(() => {
  dispose?.()
  dispose = undefined
  document.body.innerHTML = ''
  clearLiveOutput('s')
})

describe('shell card live output', () => {
  it('stays collapsed while running and shows the tail of the live output', () => {
    const lines = Array.from({ length: 9 }, (_, index) => `line ${index + 1}`).join('\n')
    noteToolOutput('s', 'call-live', { text: `${lines}\n`, totalBytes: 64, cut: false })
    const root = mount(shellCall())

    const head = root.querySelector('button[aria-expanded]')
    expect(head?.getAttribute('aria-expanded')).toBe('false')
    const preview = root.querySelector('pre[data-more]')
    expect(preview?.textContent).toBe('line 6\nline 7\nline 8\nline 9')
  })

  it('follows new output as it arrives', () => {
    noteToolOutput('s', 'call-live', { text: 'first\n', totalBytes: 6, cut: false })
    const root = mount(shellCall())
    expect(root.textContent).toContain('first')
    expect(root.querySelector('pre[data-more]')).toBeNull()

    noteToolOutput('s', 'call-live', { text: 'first\nsecond\n', totalBytes: 13, cut: false })
    expect(root.textContent).toContain('second')
  })

  it('fades the top when the tail was cut, however short it is', () => {
    noteToolOutput('s', 'call-live', { text: 'last line\n', totalBytes: 90000, cut: true })
    const root = mount(shellCall())
    expect(root.querySelector('pre[data-more]')?.textContent).toBe('last line')
  })

  it('shows the stored result once the call finishes', () => {
    noteToolOutput('s', 'call-live', { text: 'live only\n', totalBytes: 10, cut: false })
    const root = mount(
      shellCall({
        execution_status: 'succeeded',
        result: { stdout: 'stored\n', stderr: '', exit_code: 0 }
      })
    )
    expect(root.textContent).toContain('stored')
    expect(root.textContent).not.toContain('live only')
  })
})
