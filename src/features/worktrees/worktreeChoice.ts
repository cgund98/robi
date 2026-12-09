const STORAGE_KEY = 'robi.newChatWorktree'

/**
 * The new-chat worktree switch as last set on this machine. On unless it was
 * turned off: on follows the workspace's `[worktrees]` table.
 */
export function readNewChatWorktree(): boolean {
  try {
    return localStorage.getItem(STORAGE_KEY) !== 'off'
  } catch {
    return true
  }
}

export function writeNewChatWorktree(on: boolean): void {
  try {
    localStorage.setItem(STORAGE_KEY, on ? 'on' : 'off')
  } catch {
    // A blocked storage backend only costs the remembered choice.
  }
}
