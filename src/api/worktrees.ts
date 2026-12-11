import { api } from './client'
import type { components } from './schema'
import { ApiError, errorMessage, statusOf, type WorktreeDetail } from './sessions'

export type WorktreeList = components['schemas']['WorktreeListBody']
export type WorktreeEntry = components['schemas']['WorktreeEntryBody']
export type Orphan = components['schemas']['OrphanBody']
export type MergePreview = components['schemas']['MergePreviewBody']
export type MergeStatus = components['schemas']['MergeStatusBody']
export type MergeBranch = components['schemas']['MergeBranchBody']

export type MergeStrategy = 'merge' | 'squash' | 'rebase'
/** Where a new target branch starts: the host's branch or the session's base. */
export type MergeFrom = 'host' | 'base'
export type MergeSide = 'session' | 'target'
export type MergeAsk = 'resolve' | 'fix'

export type StartMergeOptions = {
  target?: string | null
  from?: MergeFrom | null
  strategy?: MergeStrategy | null
  message?: string | null
  remove?: boolean | null
}

function fail(response: Response | undefined, error: unknown, fallback: string): never {
  throw new ApiError(statusOf(response), errorMessage(error, fallback))
}

/** Every session worktree in the workspace, the cap, and the leftover directories. */
export async function listWorktrees(workspaceId: string): Promise<WorktreeList> {
  const result = await api.GET('/api/v1/workspaces/{id}/worktrees', {
    params: { path: { id: workspaceId } }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to list worktrees')
}

/** Remove a directory under `.robi/worktrees` that no session accounts for. */
export async function removeOrphan(workspaceId: string, name: string): Promise<void> {
  const result = await api.DELETE('/api/v1/workspaces/{id}/worktrees/orphans/{name}', {
    params: { path: { id: workspaceId, name } }
  })
  if (result.response.ok) {
    return
  }
  return fail(result.response, result.error, 'Failed to remove the directory')
}

/**
 * Start taking the session's tree off disk. The chat and the branch stay, and
 * uncommitted work is saved; the next send recreates the tree. Resolves once
 * the server has accepted it, with the session's worktree reading `removing`.
 */
export async function removeWorktree(sessionId: string): Promise<void> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/remove', {
    params: { path: { id: sessionId } }
  })
  if (result.response.ok) {
    return
  }
  return fail(result.response, result.error, 'Failed to remove the worktree')
}

export type CommitPreview = components['schemas']['CommitPreviewBody']
export type CommitResult = components['schemas']['CommitResultBody']
export type HookMode = 'run' | 'skip'

export type CommitOptions = {
  message: string
  /** The paths to commit. Absent commits every change. */
  paths?: string[] | null
  /** Fold into the last commit. Absent lets the commit style decide. */
  amend?: boolean | null
  /** Absent skips the hooks: the merge dialog's quick commit. */
  hooks?: HookMode | null
  approveHooks?: boolean
}

export type SquashOptions = {
  message: string
  includeUncommitted?: boolean
  hooks?: HookMode | null
  approveHooks?: boolean
}

export type DraftOptions =
  | { kind: 'commit'; paths?: string[] | null; amend?: boolean | null }
  | { kind: 'squash'; includeUncommitted?: boolean }

/** The uncommitted files, the branch's commits, and the hooks a commit runs. */
export async function previewCommit(sessionId: string): Promise<CommitPreview> {
  const result = await api.GET('/api/v1/chat_sessions/{id}/worktree/commit', {
    params: { path: { id: sessionId } }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to read the changes')
}

/**
 * Commit the tree's changes, or the chosen paths. A hook that needs approval
 * or refuses is an answer, not an error: read `status`.
 */
export async function commitChanges(
  sessionId: string,
  options: CommitOptions
): Promise<CommitResult> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/commit', {
    params: { path: { id: sessionId } },
    body: {
      message: options.message,
      paths: options.paths ?? null,
      amend: options.amend ?? null,
      hooks: options.hooks ?? null,
      approve_hooks: options.approveHooks ?? null
    }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to commit the changes')
}

/** Commit every uncommitted change in the tree, without hooks. */
export async function commitWorktree(sessionId: string, message: string): Promise<WorktreeDetail> {
  const result = await commitChanges(sessionId, { message })
  if (result.status !== 'committed') {
    throw new ApiError(409, result.output ?? 'The commit was refused')
  }
  return result.worktree
}

/** A model's suggested message. Nothing is written to the chat. */
export async function draftCommitMessage(
  sessionId: string,
  options: DraftOptions,
  signal?: AbortSignal
): Promise<string> {
  const body =
    options.kind === 'commit'
      ? { kind: 'commit', paths: options.paths ?? null, amend: options.amend ?? null }
      : { kind: 'squash', include_uncommitted: options.includeUncommitted ?? false }
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/commit/draft', {
    params: { path: { id: sessionId } },
    body,
    signal
  })
  if (result.data) {
    return result.data.message
  }
  return fail(result.response, result.error, 'No draft')
}

/** Send the failed hook's output to the agent, asking it to fix the problem. */
export async function askAgentToFixHooks(sessionId: string): Promise<void> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/commit/ask', {
    params: { path: { id: sessionId } }
  })
  if (result.response.ok) {
    return
  }
  return fail(result.response, result.error, 'The message to the agent was refused')
}

/** Squash the branch's commits into one on its base. */
export async function squashWorktree(
  sessionId: string,
  options: SquashOptions
): Promise<CommitResult> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/squash', {
    params: { path: { id: sessionId } },
    body: {
      message: options.message,
      include_uncommitted: options.includeUncommitted ?? false,
      hooks: options.hooks ?? null,
      approve_hooks: options.approveHooks ?? null
    }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to squash the branch')
}

/** Put the branch back on its tip from before the last squash or amend. */
export async function undoSquash(sessionId: string): Promise<WorktreeDetail> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/squash/undo', {
    params: { path: { id: sessionId } }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to undo the squash')
}

/**
 * Fetch the base and rebase the branch onto it. A conflict stops like a
 * merge: the merge dialog continues from there.
 */
export async function syncWorktree(sessionId: string): Promise<MergeStatus> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/sync', {
    params: { path: { id: sessionId } }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to sync with the base')
}

/**
 * Make `base` (`main`, or a remote branch such as `origin/main`) the branch's
 * base and rebase onto it. Only the commits after the old base move. A
 * conflict stops like a merge.
 */
export async function changeWorktreeBase(sessionId: string, base: string): Promise<MergeStatus> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/base', {
    params: { path: { id: sessionId } },
    body: { base }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to change the base')
}

/**
 * Rename the session's branch to a name the user typed. Refused once the
 * branch has been pushed, for a branch that existed before the session, and
 * for a name the branch pattern or another session rules out.
 */
export async function renameWorktreeBranch(
  sessionId: string,
  name: string
): Promise<WorktreeDetail> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/branch', {
    params: { path: { id: sessionId } },
    body: { name }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to rename the branch')
}

/** What merging into `target` would do, and the merge already running, if any. */
export async function previewMerge(
  sessionId: string,
  options: { target?: string | null; from?: MergeFrom | null } = {},
  signal?: AbortSignal
): Promise<MergePreview> {
  const query: { target?: string; from?: string } = {}
  if (options.target) {
    query.target = options.target
  }
  if (options.from) {
    query.from = options.from
  }
  const result = await api.GET('/api/v1/chat_sessions/{id}/worktree/merge', {
    params: { path: { id: sessionId }, query },
    signal
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to preview the merge')
}

export async function startMerge(
  sessionId: string,
  options: StartMergeOptions
): Promise<MergeStatus> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/merge', {
    params: { path: { id: sessionId } },
    body: options
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'The merge did not start')
}

/** Check the tree again and go on landing. `landAnyway` skips a failed check. */
export async function continueMerge(sessionId: string, landAnyway = false): Promise<MergeStatus> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/merge/continue', {
    params: { path: { id: sessionId } },
    body: landAnyway ? { land_anyway: true } : {}
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'The merge could not continue')
}

export async function abortMerge(sessionId: string): Promise<MergeStatus> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/merge/abort', {
    params: { path: { id: sessionId } }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'The merge could not be aborted')
}

/** Resolve one conflicting path with one side's version. */
export async function takeMergeSide(
  sessionId: string,
  path: string,
  side: MergeSide
): Promise<MergeStatus> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/merge/side', {
    params: { path: { id: sessionId } },
    body: { path, side }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, `Could not keep the ${side}'s version`)
}

/**
 * Send the agent a message asking it to resolve the conflict or fix the
 * check. The user continues the merge once its turn ends.
 */
export async function askAgentToMerge(sessionId: string, ask: MergeAsk): Promise<void> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree/merge/ask', {
    params: { path: { id: sessionId } },
    body: { ask }
  })
  if (result.response.ok) {
    return
  }
  return fail(result.response, result.error, 'The message to the agent was refused')
}
