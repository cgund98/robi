import { api } from './client'
import type { components } from './schema'
import { ApiError, errorMessage, statusOf } from './sessions'

export type EditorList = components['schemas']['EditorList']
export type EditorEntry = components['schemas']['EditorEntry']
export type PathKind = 'file' | 'dir' | 'missing'

/** Where a path is opened: the workspace, and the session whose root it is in. */
export type OpenTarget = {
  workspaceId: string
  /** The session's worktree is the root while it is on disk. Null is the workspace root. */
  sessionId?: string | null
  /** Root-relative. Empty or absent opens the root as a folder. */
  path?: string
  /** 1-based line. */
  line?: number
  /** Override the `editor` setting for this open: `zed`, `cursor`, `vscode`, `system`, ... */
  editor?: string
}

function fail(response: Response | undefined, error: unknown, fallback: string): never {
  throw new ApiError(statusOf(response), errorMessage(error, fallback))
}

export async function listEditors(refresh = false): Promise<EditorList> {
  const result = await api.GET('/api/v1/editors', {
    params: { query: refresh ? { refresh: true } : {} }
  })
  if (result.data) {
    return result.data
  }
  fail(result.response, result.error, 'Failed to list editors')
}

export async function openInEditor(target: OpenTarget): Promise<void> {
  const result = await api.POST('/api/v1/workspaces/{id}/open', {
    params: { path: { id: target.workspaceId } },
    body: {
      path: target.path ?? null,
      line: target.line ?? null,
      session_id: target.sessionId ?? null,
      editor: target.editor ?? null
    }
  })
  if (result.response.ok) {
    return
  }
  fail(result.response, result.error, 'Failed to open in the editor')
}

export async function revealPath(target: OpenTarget): Promise<void> {
  const result = await api.POST('/api/v1/workspaces/{id}/reveal', {
    params: { path: { id: target.workspaceId } },
    body: { path: target.path ?? null, session_id: target.sessionId ?? null }
  })
  if (result.response.ok) {
    return
  }
  fail(result.response, result.error, 'Failed to reveal the path')
}

/** What each of `paths` names inside the session's root, in order. */
export async function resolvePaths(
  workspaceId: string,
  sessionId: string | null,
  paths: string[]
): Promise<PathKind[]> {
  const result = await api.POST('/api/v1/workspaces/{id}/paths/resolve', {
    params: { path: { id: workspaceId } },
    body: { paths, session_id: sessionId }
  })
  if (result.data) {
    return result.data.paths.map((entry) => entry.kind as PathKind)
  }
  fail(result.response, result.error, 'Failed to resolve paths')
}
