import { createStore } from 'solid-js/store'

/** A delete or a worktree removal's current step, from a `robi.session.v1.cleanup` frame. */
export type CleanupStep = {
  job: 'delete' | 'remove'
  step: string
  /** The teardown command, when the step is one. */
  command: string | null
  index: number
  total: number
}

const [steps, setSteps] = createStore<Record<string, CleanupStep | undefined>>({})

/** The last step a session's job reported, or undefined before its first frame. */
export function cleanupStep(sessionId: string): CleanupStep | undefined {
  return steps[sessionId]
}

/** Record a progress frame. A frame without the fields is ignored. */
export function noteCleanupStep(sessionId: string, data: unknown): void {
  if (!data || typeof data !== 'object') {
    return
  }
  const frame = data as Record<string, unknown>
  if ((frame.job !== 'delete' && frame.job !== 'remove') || typeof frame.step !== 'string') {
    return
  }
  setSteps(sessionId, {
    job: frame.job,
    step: frame.step,
    command: typeof frame.command === 'string' ? frame.command : null,
    index: typeof frame.index === 'number' ? frame.index : 0,
    total: typeof frame.total === 'number' ? frame.total : 0
  })
}

/** Drop a finished job's step, so the next job does not start by showing it. */
export function clearCleanupStep(sessionId: string): void {
  setSteps(sessionId, undefined)
}

const STEP_LABEL: Record<string, string> = {
  stop: 'stopping the turn',
  snapshot: 'saving uncommitted work',
  teardown: 'running teardown',
  remove_tree: 'removing the worktree',
  branch: 'cleaning up the branch',
  sandbox: 'stopping the sandbox',
  data: 'removing chat data'
}

/**
 * `Deleting · running teardown (2/6)`, or just `Deleting…` before the first
 * frame of that job.
 */
export function cleanupText(sessionId: string, job: CleanupStep['job']): string {
  const verb = job === 'delete' ? 'Deleting' : 'Removing worktree'
  const current = cleanupStep(sessionId)
  if (!current || current.job !== job) {
    return `${verb}…`
  }
  const what =
    current.step === 'teardown' && current.command
      ? `running ${current.command}`
      : (STEP_LABEL[current.step] ?? current.step)
  return `${verb} · ${what} (${current.index}/${current.total})`
}
