import { createEffect, createSignal, onCleanup, Show } from 'solid-js'

import type { Worktree } from '../../api/sessions'
import { elapsed, phaseLabel, worktreeStep } from './worktreeSteps'
import styles from './WorktreeSetupItem.module.css'

/**
 * The transcript's card while the session's worktree is being made: the phase,
 * the command running now, and how long the phase has run. It sits after the
 * held instruction, which runs once the tree is ready.
 */
/** The row's message while a tree that existed before is made again (`RECREATING` in the worktree service). */
const RECREATING = 'recreating the worktree'

export function WorktreeSetupItem(props: { sessionId: string; worktree: Worktree }) {
  const [now, setNow] = createSignal(Date.now())
  createEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000)
    onCleanup(() => clearInterval(timer))
  })

  // A frame from the phase before can arrive after the row moved on.
  const step = () => {
    const current = worktreeStep(props.sessionId)
    return current && current.phase === props.worktree.setup_phase ? current : undefined
  }
  const since = () => props.worktree.phase_started_at ?? step()?.startedAt ?? null

  return (
    <li class={styles.card} role="status" data-testid="worktree-setup-item">
      <div class={styles.heading}>
        <span class={styles.spinner} aria-hidden="true" />
        <span>
          {props.worktree.message === RECREATING ? 'Recreating worktree' : 'Running worktree setup'}{' '}
          · {phaseLabel(props.worktree.setup_phase)}
        </span>
        <Show when={since()}>
          {(from) => <span class={styles.time}>{elapsed(from(), now())}</span>}
        </Show>
      </div>
      <Show when={step()}>
        {(current) => (
          <div class={styles.command}>
            <span class={styles.marker}>$</span>
            <span class={styles.text}>{current().command}</span>
            <Show when={current().total > 1}>
              <span class={styles.count}>
                ({current().index}/{current().total})
              </span>
            </Show>
          </div>
        )}
      </Show>
    </li>
  )
}
