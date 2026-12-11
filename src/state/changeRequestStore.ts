import { createSignal } from 'solid-js'

/**
 * A counter per session, bumped by each `robi.session.v1.change_request`
 * frame and after each push or open from this window. The pull request chip
 * and the branch menu read the status again when it moves.
 */
const [ticks, setTicks] = createSignal<Record<string, number>>({})

export const changeRequests = {
  tick: (sessionId: string): number => ticks()[sessionId] ?? 0,
  bump: (sessionId: string): void => {
    setTicks((current) => ({ ...current, [sessionId]: (current[sessionId] ?? 0) + 1 }))
  }
}
