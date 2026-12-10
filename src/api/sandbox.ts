import { ApiError, errorMessage, statusOf } from './sessions'
import { api } from './client'
import type { components } from './schema'

export type WorkspaceSandbox = components['schemas']['WorkspaceSandboxBody']

/**
 * What a new session in this workspace would run under.
 *
 * Asks for the workspace file as well as the global setting, so the menu can
 * label Default with what it would pick and where that comes from.
 */
export async function getWorkspaceSandbox(workspaceId: string): Promise<WorkspaceSandbox> {
  const result = await api.GET('/api/v1/workspaces/{id}/sandbox', {
    params: { path: { id: workspaceId } }
  })
  if (result.data) {
    return result.data
  }
  throw new ApiError(
    statusOf(result.response as { status: number } | undefined),
    errorMessage(result.error, 'Failed to read the workspace sandbox')
  )
}
