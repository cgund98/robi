import { describe, expect, it } from 'vitest'

import {
  EDIT_PREVIEW_LINES,
  SHELL_PREVIEW_LINES,
  editPreview,
  editSuggestion,
  hasDetail,
  needsDecision,
  shellOutputTail,
  exploreSummary,
  toolDetail,
  toolSummary,
  type ChatToolCall
} from './toolCallView'

function call(overrides: Partial<ChatToolCall> = {}): ChatToolCall {
  return {
    id: '1',
    name: 'read_file',
    args: { path: 'src/main.rs' },
    approval_status: 'pending',
    execution_status: 'succeeded',
    ...overrides
  }
}

describe('mcp calls', () => {
  it('labels the call and keeps the full arguments', () => {
    const args = { query: 'status', limit: 5 }
    expect(toolSummary(call({ name: 'mcp_linear_list_issues', args }))).toEqual({
      verb: 'MCP call',
      target: 'linear_list_issues'
    })
    expect(
      toolDetail(
        call({ name: 'mcp_linear_list_issues', args, result: undefined, error: undefined })
      )
    ).toEqual({
      kind: 'mcp',
      args: JSON.stringify(args, null, 2),
      output: ''
    })
  })
})

describe('skill calls', () => {
  const loaded = call({
    name: 'skill',
    args: { name: 'release-notes' },
    approval_status: 'approved',
    result: { name: 'release-notes', description: 'Draft notes', body: 'Steps…' }
  })

  it('names the skill in the row', () => {
    expect(toolSummary(loaded)).toEqual({ verb: 'Load skill', target: 'release-notes' })
  })

  it('has no body to open once loaded', () => {
    expect(hasDetail(loaded)).toBe(false)
    expect(toolDetail(loaded)).toBeNull()
  })

  it('opens to the error when the load fails', () => {
    const failed = { ...loaded, result: undefined, error: 'unknown skill: release-notes' }
    expect(hasDetail(failed)).toBe(true)
    expect(toolDetail(failed)).toEqual({ kind: 'error', text: 'unknown skill: release-notes' })
  })
})

describe('toolSummary', () => {
  it('names read, grep, find, and list', () => {
    expect(toolSummary(call())).toEqual({ verb: 'Read', target: 'src/main.rs' })
    expect(
      toolSummary(call({ args: { path: 'chat_runtime.rs', offset: 240, limit: 60 } }))
    ).toEqual({ verb: 'Read', target: 'chat_runtime.rs', range: 'L240-299' })
    expect(toolSummary(call({ args: { path: 'a.rs', limit: 20 } })).range).toBe('L1-20')
    expect(toolSummary(call({ args: { path: 'a.rs', offset: 8 } })).range).toBe('L8')
    expect(toolSummary(call({ name: 'grep', args: { pattern: 'fn main' } }))).toEqual({
      verb: 'Grepped',
      target: 'fn main'
    })
    expect(toolSummary(call({ name: 'find', args: { pattern: '*.rs' } }))).toEqual({
      verb: 'Found',
      target: '*.rs'
    })
    expect(toolSummary(call({ name: 'list_dir', args: {} }))).toEqual({
      verb: 'Listed',
      target: '.'
    })
    expect(toolSummary(call({ name: 'grant', args: { path: '.env', access: 'read' } }))).toEqual({
      verb: 'Grant',
      target: '.env'
    })
    expect(toolSummary(call({ name: 'web_search', args: { query: 'glm 5.3 context' } }))).toEqual({
      verb: 'Search',
      target: 'glm 5.3 context'
    })
    expect(
      toolSummary(call({ name: 'web_fetch', args: { url: 'https://example.com/docs' } }))
    ).toEqual({
      verb: 'Fetch',
      target: 'https://example.com/docs'
    })
    expect(toolSummary(call({ name: 'edit_file', args: { path: 'src/main.rs' } }))).toEqual({
      verb: 'Edit',
      target: 'src/main.rs'
    })
    expect(toolSummary(call({ name: 'delete_file', args: { path: '.env' } }))).toEqual({
      verb: 'Delete',
      target: '.env'
    })
    expect(toolSummary(call({ name: 'shell', args: { command: 'cargo test' } }))).toEqual({
      verb: 'Run',
      target: 'cargo'
    })
    expect(
      toolSummary(call({ name: 'shell', args: { command: 'gh pr view', unsandboxed: true } }))
    ).toEqual({
      verb: 'Run unsandboxed',
      target: 'gh'
    })
    expect(
      toolSummary(
        call({ name: 'shell', args: { command: '/usr/bin/curl -I https://example.com' } })
      )
    ).toEqual({
      verb: 'Run',
      target: 'curl'
    })
  })
})

describe('exploreSummary', () => {
  it('counts shell commands, because a child reads through the shell now', () => {
    expect(
      exploreSummary({
        mode: 'explore',
        description: 'Find resume',
        startedMs: 0,
        answer: '',
        steps: [
          { name: 'shell', target: "grep -rn 'resume' .", status: 'ok' },
          { name: 'shell', target: "sed -n '1,40p' a.rs", status: 'ok' },
          { name: 'shell', target: "sed -n '1,40p' b.rs", status: 'ok' }
        ]
      })
    ).toBe('Exploring 3 commands')
    expect(
      exploreSummary({
        mode: 'explore',
        description: '',
        startedMs: 0,
        answer: '',
        steps: []
      })
    ).toBe('Exploring')
  })

  it('still reports a read or search tool when the read tools are restored', () => {
    expect(
      exploreSummary({
        mode: 'explore',
        description: '',
        startedMs: 0,
        answer: '',
        steps: [
          { name: 'read_file', target: 'a.rs', status: 'ok' },
          { name: 'read_file', target: 'a.rs', status: 'ok' },
          { name: 'read_file', target: 'b.rs', status: 'ok' },
          { name: 'grep', target: 'resume', status: 'ok' },
          { name: 'find', target: '*.rs', status: 'ok' }
        ]
      })
    ).toBe('Exploring 2 files, 2 searches')
  })
})

describe('toolDetail', () => {
  it('keeps a shell command separate from its output', () => {
    expect(
      toolDetail(
        call({
          name: 'shell',
          args: { command: 'make lint' },
          result: { stdout: 'cargo fmt\n', stderr: '', sandboxed: true }
        })
      )
    ).toEqual({ kind: 'shell', command: 'make lint', output: 'cargo fmt\n' })
  })

  it('summarizes a retrieve page instead of the raw id', () => {
    const retrieve = call({
      name: 'retrieve',
      args: {
        id: '018f3b2c-7c1a-7a21-8c4e-9a21c4e8b0d1',
        stream: 'stderr',
        offset: 40
      },
      result: {
        stdout: '',
        stderr: 'thread panicked\nassertion failed',
        exit_code: 1,
        truncated: true,
        start_line: 40,
        end_line: 41,
        total_lines: 900,
        next_offset: 42
      }
    })
    expect(toolSummary(retrieve)).toEqual({
      verb: 'Retrieved',
      target: '018f3b2c stderr',
      range: 'L40-41'
    })
    expect(toolDetail(retrieve)).toMatchObject({
      kind: 'retrieve',
      view: {
        stream: 'stderr',
        exitCode: 1,
        truncated: true,
        startLine: 40,
        endLine: 41,
        totalLines: 900,
        nextOffset: 42,
        stderr: 'thread panicked\nassertion failed'
      }
    })
  })
})

describe('editPreview', () => {
  const patch = [
    '--- a/src/replace.rs',
    '+++ b/src/replace.rs',
    '@@ -120,4 +120,4 @@',
    ' fn a_whitespace_near_miss_says_so() {',
    '-    let error = apply_edit(" beta\\n", "beta\\n", "gamma\\n", false).unwrap_err();',
    '+    let error = apply_edit("  beta\\n", " beta\\n", "gamma\\n", false).unwrap_err();',
    '     assert!(error.contains("whitespace"), "{error}");',
    ...Array.from({ length: 30 }, (_, index) => `+    let extra_${index} = 1;`)
  ].join('\n')

  it('keeps the called path, the counts, and the first lines of the diff', () => {
    const preview = editPreview(
      call({
        name: 'edit_file',
        args: { path: 'src/replace.rs' },
        result: { path: 'src/replace.rs', additions: 31, deletions: 1, patch }
      })
    )
    expect(preview?.path).toBe('src/replace.rs')
    expect(preview?.fullPath).toBe('src/replace.rs')
    expect(preview?.additions).toBe(31)
    expect(preview?.deletions).toBe(1)
    expect(preview?.lines).toHaveLength(EDIT_PREVIEW_LINES)
    expect(preview?.hidden).toBe(10)
    expect(preview?.lines[0]).toMatchObject({ kind: 'context', lineNo: 120 })
    expect(preview?.lines[1]).toMatchObject({ kind: 'del', lineNo: 121 })
    expect(preview?.lines[2]).toMatchObject({ kind: 'add', lineNo: 121 })
  })

  it('shows the path the tool was called with', () => {
    const preview = editPreview(
      call({
        name: 'write_file',
        args: { path: '/tmp/test.md' },
        result: {
          path: '../../../../../private/tmp/test.md',
          additions: 3,
          deletions: 0,
          patch: ''
        }
      })
    )
    expect(preview?.path).toBe('/tmp/test.md')
    expect(preview?.fullPath).toBe('../../../../../private/tmp/test.md')

    const outside = editPreview(
      call({
        name: 'edit_file',
        args: { path: '../gopi/test.md' },
        result: { path: '../gopi/test.md', additions: 0, deletions: 0, patch: '' }
      })
    )
    expect(outside?.path).toBe('../gopi/test.md')
  })
})

describe('editSuggestion', () => {
  it('diffs the proposed replacement and stops at the same line cap', () => {
    const preview = editSuggestion(
      call({
        name: 'edit_file',
        execution_status: 'not_started',
        args: {
          path: 'src/Transcript.module.css',
          old_string: 'color: var(--ink);\n',
          new_string: 'color: var(--ink-bright);\n'
        }
      })
    )
    expect(preview?.path).toBe('src/Transcript.module.css')
    expect(preview?.additions).toBe(1)
    expect(preview?.deletions).toBe(1)
    expect(preview?.lines.map((line) => line.kind)).toEqual(['del', 'add'])

    const long = editSuggestion(
      call({
        name: 'edit_file',
        execution_status: 'not_started',
        args: {
          path: 'src/main.rs',
          old_string: 'keep\n',
          new_string: ['keep', ...Array.from({ length: 40 }, () => 'extra')].join('\n')
        }
      })
    )
    expect(long?.lines).toHaveLength(EDIT_PREVIEW_LINES)
    expect(long?.hidden).toBe(40 + 1 - EDIT_PREVIEW_LINES)
  })
})

describe('needsDecision', () => {
  it('is only a paused call that has not started', () => {
    const waiting = call({ execution_status: 'not_started' })
    expect(needsDecision(waiting, 'idle')).toBe(true)
    expect(needsDecision(waiting, 'thinking')).toBe(false)
    expect(needsDecision(call({ execution_status: 'succeeded' }), 'idle')).toBe(false)
    expect(
      needsDecision(call({ approval_status: 'approved', execution_status: 'not_started' }), 'idle')
    ).toBe(false)
  })
})

describe('toolDetail', () => {
  it('prefers the error and numbers read_file lines', () => {
    expect(toolDetail(call({ error: 'denied' }))).toEqual({ kind: 'error', text: 'denied' })
    expect(hasDetail(call({ error: 'denied' }))).toBe(true)
    expect(
      toolDetail(
        call({
          result: { content: 'a\nb', start_line: 4 }
        })
      )
    ).toEqual({ kind: 'code', startLine: 4, lines: ['a', 'b'] })
  })
})

describe('shell output tail', () => {
  it('keeps the last lines, which is where a command fails', () => {
    const output = ['a', 'b', 'c', 'd', 'e', 'f'].join('\n')
    expect(shellOutputTail(output)).toEqual(['c', 'd', 'e', 'f'])
    expect(SHELL_PREVIEW_LINES).toBe(4)
  })

  it('keeps short output whole and drops a trailing blank line', () => {
    expect(shellOutputTail('one\ntwo\n')).toEqual(['one', 'two'])
    expect(shellOutputTail('')).toEqual([])
    expect(shellOutputTail('   ')).toEqual([])
  })

  it('honours an explicit count', () => {
    expect(shellOutputTail('a\nb\nc', 1)).toEqual(['c'])
    expect(shellOutputTail('a\nb\nc', 0)).toEqual([])
  })
})
