import { Show } from 'solid-js'

import { isWorktreeCapError, worktrees } from '../../state/worktreeStore'
import styles from './ManageWorktreesButton.module.css'

/**
 * Under an error: when the send was refused because the workspace is at its
 * worktree cap, a button that opens the worktrees list to free a slot.
 */
export function ManageWorktreesButton(props: { error: string | null | undefined }) {
  return (
    <Show when={isWorktreeCapError(props.error)}>
      <button
        type="button"
        class={styles.button}
        data-testid="manage-worktrees"
        onClick={() => worktrees.openList()}
      >
        Manage worktrees
      </button>
    </Show>
  )
}
