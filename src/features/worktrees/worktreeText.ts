import type { WorktreeEntry } from '../../api/worktrees'

const DAY_MS = 24 * 60 * 60 * 1000

/** States with a tree on disk, or on its way there. They count against the cap. */
export const HOLDS_A_TREE = new Set([
  'preparing',
  'awaiting_setup',
  'ready',
  'setup_failed',
  'removing'
])

export const STATE_LABEL: Record<string, string> = {
  preparing: 'Setting up',
  awaiting_setup: 'Waiting for approval',
  ready: 'Ready',
  setup_failed: 'Setup failed',
  removing: 'Removing',
  removed: 'Removed',
  merged: 'Merged',
  root: 'Workspace root'
}

export function plural(count: number, one: string, many: string): string {
  return `${count} ${count === 1 ? one : many}`
}

/** The last eight hex characters, the same slice the server names trees by. */
export function shortId(id: string): string {
  const hex = id.replace(/-/g, '')
  return hex.length >= 8 ? hex.slice(-8) : id
}

export function entryTitle(entry: Pick<WorktreeEntry, 'title' | 'session_id'>): string {
  const title = entry.title?.trim()
  return title && title.length > 0 ? title : `Untitled · ${shortId(entry.session_id)}`
}

/** `idle 3 days`, or `active today` inside the first day. */
export function idleText(lastActiveAt: string, now: number): string | null {
  const at = Date.parse(lastActiveAt)
  if (Number.isNaN(at)) {
    return null
  }
  const days = Math.floor((now - at) / DAY_MS)
  return days < 1 ? 'active today' : `idle ${plural(days, 'day', 'days')}`
}

/** `removed in 2 days`, from the idle job's `prune_at`. */
export function pruneText(pruneAt: string | null | undefined, now: number): string | null {
  if (!pruneAt) {
    return null
  }
  const at = Date.parse(pruneAt)
  if (Number.isNaN(at)) {
    return null
  }
  const days = Math.ceil((at - now) / DAY_MS)
  return days < 1 ? 'removed within a day' : `removed in ${plural(days, 'day', 'days')}`
}

/** `+3 commits · 4 uncommitted · 12 behind main`; parts the server could not count are left out. */
export function countsText(entry: WorktreeEntry, hostBranch: string | null | undefined): string {
  const parts: string[] = []
  if (entry.commits !== null && entry.commits !== undefined) {
    parts.push(`+${plural(entry.commits, 'commit', 'commits')}`)
  }
  if (entry.uncommitted !== null && entry.uncommitted !== undefined) {
    parts.push(`${entry.uncommitted} uncommitted`)
  }
  if (entry.behind !== null && entry.behind !== undefined && hostBranch) {
    parts.push(`${entry.behind} behind ${hostBranch}`)
  }
  return parts.join(' · ')
}

const IN_PROGRESS_LABEL: Record<string, string> = {
  merge: 'Merge in progress',
  rebase: 'Rebase in progress',
  cherry_pick: 'Cherry-pick in progress'
}

export function inProgressText(kind: string | null | undefined): string | null {
  if (!kind) {
    return null
  }
  return IN_PROGRESS_LABEL[kind] ?? `${kind} in progress`
}

export function shortCommit(commit: string | null | undefined): string {
  return commit ? commit.slice(0, 7) : ''
}
