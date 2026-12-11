import { api } from './client'
import type { components } from './schema'
import { ApiError, errorMessage, statusOf } from './sessions'

export type ChangeRequest = components['schemas']['ChangeRequestBody']
export type ChangeRequestStatus = components['schemas']['ChangeRequestStatusBody']
export type PushResult = components['schemas']['PushResultBody']
export type ChangeRequestDraft = components['schemas']['ChangeRequestDraftBody']
export type Feedback = components['schemas']['FeedbackBody']
export type FeedbackItem = components['schemas']['FeedbackItemBody']

export type OpenChangeRequestOptions = {
  title: string
  body?: string | null
  target?: string | null
  draft?: boolean | null
}

function fail(response: Response | undefined, error: unknown, fallback: string): never {
  throw new ApiError(statusOf(response), errorMessage(error, fallback))
}

/** The branch's remote, whether `gh` reaches its forge, and the stored pull request. */
export async function getChangeRequest(sessionId: string): Promise<ChangeRequestStatus> {
  const result = await api.GET('/api/v1/chat_sessions/{id}/change_request', {
    params: { path: { id: sessionId } }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to read the pull request')
}

/**
 * Push the branch. A rejection that needs a force push comes back with
 * `needs_force`; send `force` only after the user confirmed that one push.
 */
export async function pushBranch(sessionId: string, force = false): Promise<PushResult> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/change_request/push', {
    params: { path: { id: sessionId } },
    body: { force }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to push')
}

/** Push if needed, then link the branch's open pull request or open one. */
export async function openChangeRequest(
  sessionId: string,
  options: OpenChangeRequestOptions
): Promise<ChangeRequest> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/change_request', {
    params: { path: { id: sessionId } },
    body: options
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to open the pull request')
}

/** A suggested title and body. Nothing is sent. */
export async function draftChangeRequest(sessionId: string): Promise<ChangeRequestDraft> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/change_request/draft', {
    params: { path: { id: sessionId } }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to draft the pull request')
}

/** Link a pull request by URL, `#123`, or `123`. */
export async function linkChangeRequest(
  sessionId: string,
  reference: string
): Promise<ChangeRequest> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/change_request/link', {
    params: { path: { id: sessionId } },
    body: { reference }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to link the pull request')
}

/** Ask the forge for the pull request's state now. */
export async function refreshChangeRequest(sessionId: string): Promise<ChangeRequestStatus> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/change_request/refresh', {
    params: { path: { id: sessionId } }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to refresh the pull request')
}

/** The open pull request's review threads, comments, reviews, and failing checks. */
export async function getFeedback(sessionId: string, signal?: AbortSignal): Promise<Feedback> {
  const result = await api.GET('/api/v1/chat_sessions/{id}/change_request/feedback', {
    params: { path: { id: sessionId } },
    signal
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to read the review feedback')
}

/**
 * Send the picked items to the agent as one message. They are marked sent once
 * the message is accepted.
 */
export async function sendFeedback(sessionId: string, ids: string[]): Promise<Feedback> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/change_request/feedback/send', {
    params: { path: { id: sessionId } },
    body: { ids }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to send the feedback')
}

/** Hide the picked items from the new count until they are edited. */
export async function dismissFeedback(sessionId: string, ids: string[]): Promise<Feedback> {
  const result = await api.POST('/api/v1/chat_sessions/{id}/change_request/feedback/dismiss', {
    params: { path: { id: sessionId } },
    body: { ids }
  })
  if (result.data) {
    return result.data
  }
  return fail(result.response, result.error, 'Failed to dismiss the feedback')
}
