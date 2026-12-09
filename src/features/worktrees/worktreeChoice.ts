const STORAGE_KEY = 'robi.newChatWorktree'

/**
 * The new-chat worktree switch as last set on this machine. Off unless it was
 * turned on: a new chat works in the workspace root until someone asks for a
 * tree.
 */
export function readNewChatWorktree(): boolean {
  try {
    return localStorage.getItem(STORAGE_KEY) === 'on'
  } catch {
    return false
  }
}

export function writeNewChatWorktree(on: boolean): void {
  try {
    localStorage.setItem(STORAGE_KEY, on ? 'on' : 'off')
  } catch {
    // A blocked storage backend only costs the remembered choice.
  }
}
