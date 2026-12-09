import { createStore } from 'solid-js/store'

/** The setup command running now, from a `robi.session.v1.worktree` frame. */
export type WorktreeStep = {
  phase: string
  command: string
  index: number
  total: number
  startedAt: string
}

const [steps, setSteps] = createStore<Record<string, WorktreeStep | undefined>>({})

/** The last step a session reported, or undefined before its first frame. */
export function worktreeStep(sessionId: string): WorktreeStep | undefined {
  return steps[sessionId]
}

/** Record a progress frame. A frame without the fields is ignored. */
export function noteWorktreeStep(sessionId: string, data: unknown): void {
  if (!data || typeof data !== 'object') {
    return
  }
  const frame = data as Record<string, unknown>
  if (typeof frame.phase !== 'string' || typeof frame.command !== 'string') {
    return
  }
  setSteps(sessionId, {
    phase: frame.phase,
    command: frame.command,
    index: typeof frame.index === 'number' ? frame.index : 0,
    total: typeof frame.total === 'number' ? frame.total : 0,
    startedAt: typeof frame.started_at === 'string' ? frame.started_at : new Date().toISOString()
  })
}

export function phaseLabel(phase: string | null | undefined): string {
  switch (phase) {
    case 'create':
      return 'creating worktree'
    case 'host':
      return 'host setup'
    case 'sandbox':
      return 'sandbox setup'
    default:
      return 'preparing'
  }
}

/** `m:ss` since `since`, or `h:mm:ss` past an hour. */
export function elapsed(since: string, now: number): string {
  const seconds = Math.max(0, Math.floor((now - Date.parse(since)) / 1000))
  const s = String(seconds % 60).padStart(2, '0')
  const minutes = Math.floor(seconds / 60)
  if (minutes < 60) {
    return `${minutes}:${s}`
  }
  return `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, '0')}:${s}`
}
