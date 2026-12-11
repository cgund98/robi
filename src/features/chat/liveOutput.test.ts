import { describe, expect, it } from 'vitest'

import {
  clearLiveOutput,
  liveOutput,
  newerTail,
  noteToolOutput,
  parseToolOutput,
  terminalText
} from './liveOutput'

const tail = (text: string, totalBytes: number, cut = false) => ({ text, totalBytes, cut })

describe('live output', () => {
  it('keeps the tail with more bytes behind it', () => {
    const older = tail('one\n', 4)
    const newer = tail('one\ntwo\n', 8)
    expect(newerTail(older, newer)).toBe(newer)
    expect(newerTail(newer, older)).toBe(newer)
    expect(newerTail(undefined, older)).toBe(older)
  })

  it('takes a resend of the same tail', () => {
    const first = tail('quiet\n', 6)
    const again = tail('quiet\n', 6)
    expect(newerTail(first, again)).toBe(again)
  })

  it('shows a carriage-return progress line at its latest state', () => {
    expect(terminalText('10%\r50%\r100%\ndone\r\n')).toBe('100%\ndone\n')
    expect(terminalText('plain\n')).toBe('plain\n')
  })

  it('parses a tool_output frame and rejects anything else', () => {
    expect(parseToolOutput({ tool_call_id: 'c', text: 'x', total_bytes: 9000, cut: true })).toEqual(
      { callId: 'c', tail: { text: 'x', totalBytes: 9000, cut: true } }
    )
    expect(parseToolOutput({ tool_call_id: 'c', text: 'x', total_bytes: 1 })).toBeNull()
    expect(parseToolOutput(null)).toBeNull()
  })

  it('replaces a call tail and clears a session when its turn ends', () => {
    noteToolOutput('s1', 'call-1', tail('one\n', 4))
    noteToolOutput('s1', 'call-1', tail('one\ntwo\n', 8))
    noteToolOutput('s1', 'call-1', tail('one\n', 4))
    noteToolOutput('s2', 'call-2', tail('other\n', 6, true))
    expect(liveOutput('call-1')).toEqual({ text: 'one\ntwo\n', cut: false })
    expect(liveOutput('call-2')?.cut).toBe(true)
    clearLiveOutput('s1')
    expect(liveOutput('call-1')).toBeNull()
    expect(liveOutput('call-2')?.text).toBe('other\n')
    clearLiveOutput('s2')
  })
})
