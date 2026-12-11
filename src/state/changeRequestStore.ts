import { createSignal } from 'solid-js'

import type { ChangeRequestStatus } from '../api/changeRequests'

/**
 * A counter per session, bumped by each `robi.session.v1.change_request`
 * frame and after each push or open from this window. The pull request chip
 * and the branch menu read the status again when it moves.
 */
const [ticks, setTicks] = createSignal<Record<string, number>>({})

/**
 * The last status read for each session, so the window bar draws a session's
 * pull request at once on a switch back, while the fresh read is in flight.
 * Keyed by session: one chat's status is never drawn for another.
 */
const [statuses, setStatuses] = createSignal<Record<string, ChangeRequestStatus>>({})

export const changeRequests = {
  tick: (sessionId: string): number => ticks()[sessionId] ?? 0,
  bump: (sessionId: string): void => {
    setTicks((current) => ({ ...current, [sessionId]: (current[sessionId] ?? 0) + 1 }))
  },
  /** The last status read for the session, or undefined before its first read. */
  status: (sessionId: string): ChangeRequestStatus | undefined => statuses()[sessionId],
  remember: (sessionId: string, status: ChangeRequestStatus): void => {
    setStatuses((current) => ({ ...current, [sessionId]: status }))
  }
}
