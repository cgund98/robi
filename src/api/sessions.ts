import { api } from './client'
import type { components } from './schema'

export type ChatSession = components['schemas']['ChatSession']

export class ApiError extends Error {
  readonly status: number

  constructor(status: number, message: string) {
    super(message)
    this.name = 'ApiError'
    this.status = status
  }
}

export function errorMessage(error: unknown, fallback: string): string {
  if (error && typeof error === 'object' && 'error' in error) {
    const value = (error as { error?: unknown }).error
    if (typeof value === 'string' && value.length > 0) {
      return value
    }
  }
  if (typeof error === 'string' && error.length > 0) {
    return error
  }
  return fallback
}

export function statusOf(response: { status: number } | undefined): number {
  return response?.status ?? 500
}

export async function listSessions(workspaceId: string): Promise<ChatSession[]> {
  const result = await api.GET('/api/v1/chat_sessions', {
    params: { query: { workspace_id: workspaceId } }
  })
  if (result.data) {
    return result.data
  }
  throw new ApiError(
    statusOf(result.response as { status: number } | undefined),
    errorMessage(result.error, 'Failed to list chat sessions')
  )
}

export type AgentMode = 'ask' | 'plan' | 'agent'

/** The sandbox a session runs in. */
export type SandboxMechanism = 'os' | 'container' | 'microvm'

/** What a new chat asks for. `default` lets the first sandboxed command decide. */
export type SandboxChoice = 'default' | SandboxMechanism

export type ModeOverrideBody = {
  model?: string | null
  reasoning_effort?: string | null
}

export type ModelConfigBody = {
  agent?: ModeOverrideBody
  ask?: ModeOverrideBody
  plan?: ModeOverrideBody
}

export async function createSession(
  workspaceId: string,
  title?: string | null,
  options?: {
    mode?: AgentMode
    modelConfig?: ModelConfigBody
    worktree?: boolean
    /** The worktree's branch, used as typed. Omitted lets robi name it. */
    branch?: string
    /** Omitted or `default` leaves the sandbox to the workspace and settings. */
    sandboxMechanism?: SandboxChoice
  }
): Promise<ChatSession> {
  const result = await api.POST('/api/v1/chat_sessions', {
    body: {
      workspace_id: workspaceId,
      ...(title === undefined ? {} : { title }),
      ...(options?.mode === undefined ? {} : { mode: options.mode }),
      ...(options?.modelConfig === undefined ? {} : { model_config: options.modelConfig }),
      ...(options?.worktree === undefined ? {} : { worktree: options.worktree }),
      ...(options?.branch ? { branch: options.branch } : {}),
      ...(options?.sandboxMechanism === undefined
        ? {}
        : { sandbox_mechanism: options.sandboxMechanism })
    }
  })
  if (result.data) {
    return result.data
  }
  throw new ApiError(
    statusOf(result.response as { status: number } | undefined),
    errorMessage(result.error, 'Failed to create chat session')
  )
}

export async function getSession(id: string): Promise<ChatSession> {
  const result = await api.GET('/api/v1/chat_sessions/{id}', {
    params: { path: { id } }
  })
  if (result.data) {
    return result.data
  }
  throw new ApiError(
    statusOf(result.response as { status: number } | undefined),
    errorMessage(result.error, 'Failed to load chat session')
  )
}

export async function updateSession(id: string, title: string): Promise<ChatSession> {
  return patchSession(id, { title })
}

export async function patchSession(
  id: string,
  body: { title?: string; mode?: AgentMode; model_config?: ModelConfigBody }
): Promise<ChatSession> {
  const result = await api.PATCH('/api/v1/chat_sessions/{id}', {
    params: { path: { id } },
    body
  })
  if (result.data) {
    return result.data
  }
  throw new ApiError(
    statusOf(result.response as { status: number } | undefined),
    errorMessage(result.error, 'Failed to update chat session')
  )
}

/**
 * Start deleting a session. Resolves once the server has accepted it;
 * `robi.session.v1.deleted` says when the session is gone.
 */
export async function deleteSession(id: string): Promise<void> {
  const result = await api.DELETE('/api/v1/chat_sessions/{id}', {
    params: { path: { id } }
  })
  if (result.response.ok) {
    return
  }
  throw new ApiError(
    statusOf(result.response as { status: number } | undefined),
    errorMessage(result.error, 'Failed to delete chat session')
  )
}

export function sessionDisplayTitle(
  session: Pick<ChatSession, 'title'> | null | undefined
): string {
  const title = session?.title?.trim()
  return title && title.length > 0 ? title : 'New chat'
}

export type Worktree = components['schemas']['WorktreeBody']
export type WorktreeDetail = components['schemas']['WorktreeDetail']
export type WorktreeAction = 'approve' | 'skip' | 'retry' | 'continue_without_setup'

/** What the worktree card shows: the commands an approval runs, the log path. */
export async function getWorktree(id: string): Promise<WorktreeDetail> {
  const result = await api.GET('/api/v1/chat_sessions/{id}/worktree', {
    params: { path: { id } }
  })
  if (result.data) {
    return result.data
  }
  throw new ApiError(
    statusOf(result.response as { status: number } | undefined),
    errorMessage(result.error, 'Failed to read the worktree')
  )
}

/**
 * Apply a decision from the worktree card. Returns once it is stored; a setup
 * it starts runs in the background and reports through the session's row.
 */
export async function decideWorktree(id: string, action: WorktreeAction): Promise<WorktreeDetail> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/worktree', {
    params: { path: { id } },
    body: { action }
  })
  if (result.data) {
    return result.data
  }
  throw new ApiError(
    statusOf(result.response as { status: number } | undefined),
    errorMessage(result.error, 'The worktree decision was refused')
  )
}
