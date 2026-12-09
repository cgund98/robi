import type { MergeStrategy } from '../../api/worktrees'

const STORAGE_KEY = 'robi.mergeStrategy'

const STRATEGIES: readonly MergeStrategy[] = ['rebase', 'merge', 'squash']

/**
 * The strategy last picked from the merge button's menu, or null when none was
 * picked on this machine. A stored value wins over `worktree_merge_strategy`.
 */
export function readMergeStrategy(): MergeStrategy | null {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    return STRATEGIES.find((strategy) => strategy === raw) ?? null
  } catch {
    return null
  }
}

export function writeMergeStrategy(strategy: MergeStrategy): void {
  try {
    localStorage.setItem(STORAGE_KEY, strategy)
  } catch {
    // A blocked storage backend only costs the remembered choice.
  }
}
