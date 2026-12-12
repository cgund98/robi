import { describe, expect, it } from 'vitest'

import type { ChatMessage } from '../../api/messages'
import type { ChatToolCall } from './toolCallView'
import { runLabel, turnItems, type TurnItem } from './toolRuns'

function call(id: string, overrides: Partial<ChatToolCall> = {}): ChatToolCall {
  return {
    id,
    name: 'shell',
    args: { command: 'ls' },
    approval_status: 'approved',
    execution_status: 'succeeded',
    ...overrides
  }
}

function assistant(id: string, content: string, calls: ChatToolCall[] = []): ChatMessage {
  return { id, role: 'assistant', content, tool_calls: calls } as unknown as ChatMessage
}

function user(id: string): ChatMessage {
  return { id, role: 'user', content: 'go', tool_calls: [] } as unknown as ChatMessage
}

function shape(items: TurnItem[]): string[] {
  return items.map((item) =>
    item.kind === 'text'
      ? `text:${item.id}`
      : item.kind === 'review'
        ? item.id
        : `${item.folded ? 'folded' : 'open'}:${item.calls.map((c) => c.id).join(',')}`
  )
}

describe('turnItems', () => {
  it('keeps the first run open until a reply follows it', () => {
    const working = [user('u'), assistant('a1', '', [call('1')]), assistant('a2', '', [call('2')])]
    expect(shape(turnItems(working, 'thinking'))).toEqual(['open:1,2'])

    const replied = [...working, assistant('a3', 'Done.')]
    expect(shape(turnItems(replied, 'idle'))).toEqual(['folded:1,2', 'text:a3'])
  })

  it('folds runs between replies and leaves the live run open', () => {
    const messages = [
      user('u'),
      assistant('a1', 'Looking.', [call('1')]),
      assistant('a2', '', [call('2')]),
      assistant('a3', 'Found it.', [call('3')])
    ]
    expect(shape(turnItems(messages, 'thinking'))).toEqual([
      'text:a1',
      'folded:1,2',
      'text:a3',
      'open:3'
    ])
  })

  it('leaves the last run open when a turn ends without a reply', () => {
    const messages = [assistant('a1', 'Trying.', [call('1', { execution_status: 'failed' })])]
    expect(shape(turnItems(messages, 'idle'))).toEqual(['text:a1', 'open:1'])
  })

  it('folds the last run once a user message follows the turn', () => {
    const messages = [user('u'), assistant('a1', 'Checking.', [call('1'), call('2')])]
    expect(shape(turnItems(messages, 'idle', true))).toEqual(['text:a1', 'folded:1,2'])
  })

  it('never folds a run that waits on approval', () => {
    const pending = call('1', { approval_status: 'pending', execution_status: 'not_started' })
    const messages = [assistant('a1', '', [pending]), assistant('a2', 'Stale reply.')]
    expect(shape(turnItems(messages, 'idle'))).toEqual(['open:1', 'text:a2'])
    expect(shape(turnItems([assistant('a1', '', [pending])], 'idle', true))).toEqual(['open:1'])
  })

  it('ids a run by its first call', () => {
    const items = turnItems([assistant('a1', '', [call('x'), call('y')])], 'idle')
    expect(items[0]?.id).toBe('run:x')
  })
})

describe('runLabel', () => {
  it('counts shell calls as commands', () => {
    expect(runLabel([call('1')], 'idle')).toEqual({ text: 'Ran 1 command', rejected: 0, failed: 0 })
    expect(runLabel([call('1'), call('2'), call('3')], 'idle').text).toBe('Ran 3 commands')
  })

  it('names other tools in the order they first appear', () => {
    const calls = [
      call('1', { name: 'web_search' }),
      call('2'),
      call('3', { name: 'web_search' }),
      call('4', { name: 'web_fetch' }),
      call('5', { name: 'delegate' }),
      call('6', { name: 'skill' })
    ]
    expect(runLabel(calls, 'idle').text).toBe(
      'Searched the web 2 times, ran 1 command, fetched 1 page, ran 1 agent, loaded 1 skill'
    )
  })

  it('puts MCP calls and removed tools under called tools', () => {
    const calls = [call('1', { name: 'mcp_linear_list' }), call('2', { name: 'read_file' })]
    expect(runLabel(calls, 'idle').text).toBe('Called 2 tools')
  })

  it('counts rejected and failed calls apart', () => {
    const calls = [
      call('1'),
      call('2', { execution_status: 'failed' }),
      call('3', { execution_status: 'timed_out' }),
      call('4', { approval_status: 'rejected', execution_status: 'failed' })
    ]
    expect(runLabel(calls, 'idle')).toEqual({ text: 'Ran 4 commands', rejected: 1, failed: 2 })
  })
})
