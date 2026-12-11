/** States with a tree on disk, or on its way there. */
export const HOLDS_A_TREE = new Set([
  'preparing',
  'awaiting_setup',
  'ready',
  'setup_failed',
  'removing'
])

/** States with a branch worth naming. `removed` and `merged` show it dimmed. */
export const SHOWN = new Set([...HOLDS_A_TREE, 'removed', 'merged'])

export const GONE_HINT = 'Worktree removed; sending another message recreates it'

export const STATE_LABEL: Record<string, string> = {
  preparing: 'Setting up',
  awaiting_setup: 'Waiting for approval',
  ready: 'Ready',
  setup_failed: 'Setup failed',
  removing: 'Removing',
  removed: 'Removed',
  merged: 'Merged'
}
