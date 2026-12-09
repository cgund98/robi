import { describe, expect, it } from 'vitest'

import { MAX_HIGHLIGHT_LENGTH, cachedShellTokens, highlightShell } from './shellHighlight'

function text(lines: { content: string }[][]): string {
  return lines.map((line) => line.map((token) => token.content).join('')).join('\n')
}

describe('highlightShell', () => {
  it('colors a command and keeps its text', async () => {
    const command = "cd src && grep -n 'fn main' *.rs | head -5"
    const lines = await highlightShell(command)
    expect(lines).not.toBeNull()
    expect(text(lines!)).toBe(command)
    expect(lines!.flat().some((token) => token.color)).toBe(true)
  })

  it('keeps the lines of a heredoc', async () => {
    const command = "python3 - <<'PY'\nprint('hi')\nPY"
    const lines = await highlightShell(command)
    expect(lines).toHaveLength(3)
    expect(text(lines!)).toBe(command)
  })

  it('caches by command text', async () => {
    const command = 'ls -la'
    expect(cachedShellTokens(command)).toBeUndefined()
    const lines = await highlightShell(command)
    expect(cachedShellTokens(command)).toBe(lines)
  })

  it('leaves an empty or very long command plain', async () => {
    expect(await highlightShell('')).toBeNull()
    expect(await highlightShell('x'.repeat(MAX_HIGHLIGHT_LENGTH + 1))).toBeNull()
  })
})
