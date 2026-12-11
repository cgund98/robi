import { createStore, produce } from 'solid-js/store'

/**
 * The output tail of each shell call running now, from
 * `robi.agent.v1.tool_output`.
 *
 * Each frame carries the whole tail, so the newest frame is all there is to
 * keep: a dropped frame or a reload is repaired by the next one, and the server
 * sends one at least every two seconds while the call runs. A preview only:
 * the call's stored result replaces it once the call finishes. Keyed by tool
 * call id.
 */

export type OutputTail = {
  /** Both streams, in the order they were printed, capped by the server. */
  text: string
  /** Bytes of output so far, kept or cut. Larger is newer. */
  totalBytes: number
  /** Output before `text` was cut off. */
  cut: boolean
}

type LiveTail = OutputTail & { sessionId: string }

/** Keep the newer of two tails. Pure, so the rule is testable without the store. */
export function newerTail<T extends OutputTail>(previous: T | undefined, next: T): T {
  return previous && previous.totalBytes > next.totalBytes ? previous : next
}

/**
 * What a terminal would show: a carriage return rewinds to the start of its line,
 * so a progress bar shows its latest state instead of every frame it drew.
 */
export function terminalText(text: string): string {
  if (!text.includes('\r')) {
    return text
  }
  return text
    .split('\n')
    .map((line) => {
      const trimmed = line.endsWith('\r') ? line.slice(0, -1) : line
      const at = trimmed.lastIndexOf('\r')
      return at < 0 ? trimmed : trimmed.slice(at + 1)
    })
    .join('\n')
}

const [tails, setTails] = createStore<Record<string, LiveTail>>({})

export function noteToolOutput(sessionId: string, callId: string, tail: OutputTail) {
  setTails(callId, (previous) => newerTail(previous, { ...tail, sessionId }))
}

/** A running call's output so far, as a terminal shows it. */
export function liveOutput(callId: string): { text: string; cut: boolean } | null {
  const tail = tails[callId]
  if (!tail) {
    return null
  }
  return { text: terminalText(tail.text), cut: tail.cut }
}

/** Forget a session's tails once its turn ends: the stored results replace them. */
export function clearLiveOutput(sessionId: string) {
  setTails(
    produce((all) => {
      for (const [callId, tail] of Object.entries(all)) {
        if (tail.sessionId === sessionId) {
          delete all[callId]
        }
      }
    })
  )
}

/** Parse a `tool_output` frame's data. `null` when it is not one. */
export function parseToolOutput(data: unknown): { callId: string; tail: OutputTail } | null {
  if (typeof data !== 'object' || data === null) {
    return null
  }
  const value = data as Record<string, unknown>
  const callId = value.tool_call_id
  const text = value.text
  const totalBytes = value.total_bytes
  const cut = value.cut
  if (
    typeof callId !== 'string' ||
    typeof text !== 'string' ||
    typeof totalBytes !== 'number' ||
    typeof cut !== 'boolean'
  ) {
    return null
  }
  return { callId, tail: { text, totalBytes, cut } }
}
