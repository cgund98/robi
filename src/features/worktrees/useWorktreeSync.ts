import { createEffect, createMemo, on } from 'solid-js'

import { chat } from '../../state/chatStore'
import { workspaces } from '../../state/workspaceStore'
import { worktrees } from '../../state/worktreeStore'

/**
 * Keep the worktree list for the open workspace current: read it when the
 * workspace changes, and again when any session's worktree state changes,
 * which is when the `used/max` count in the sidebar can move.
 */
export function useWorktreeSync(): void {
  createEffect(() => {
    void worktrees.load(workspaces.activeWorkspaceId)
  })

  const fingerprint = createMemo(() =>
    chat.sessions
      .map((session) => `${session.id}:${session.worktree?.state ?? ''}`)
      .sort()
      .join(',')
  )
  createEffect(
    on(
      fingerprint,
      () => {
        worktrees.scheduleReload()
      },
      { defer: true }
    )
  )
}
