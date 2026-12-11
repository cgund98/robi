import { createResource, Show } from 'solid-js'

import {
  getChangeRequest,
  refreshChangeRequest,
  type ChangeRequestStatus
} from '../../api/changeRequests'
import type { Worktree } from '../../api/sessions'
import { removeWorktree } from '../../api/worktrees'
import { reporting } from '../../features/editor/open'
import { changeRequests } from '../../state/changeRequestStore'
import { GitPullRequest } from '../ui/icons'
import styles from './PullRequestChip.module.css'

/** Sessions whose pull request was asked of the forge since this window opened. */
const refreshed = new Set<string>()

const STATE_LABEL: Record<string, string> = {
  draft: 'Draft',
  open: 'Open',
  merged: 'Merged',
  closed: 'Closed'
}

export type PullRequestChipProps = {
  sessionId: string | null
  worktree: Worktree | null | undefined
  /** Called after Clean up, so the session row is read again. */
  onChanged?: (sessionId: string) => void
}

/**
 * The open session's pull request, in the window bar beside the branch: its
 * number and state, linking to the forge. The first read for a session asks
 * the forge for the state (and links an open pull request the branch already
 * has); later reads follow `robi.session.v1.change_request` frames. A merged
 * one offers **Clean up**: remove the tree and the local branch.
 */
export function PullRequestChip(props: PullRequestChipProps) {
  const ready = () => props.worktree?.state === 'ready'
  const [status] = createResource(
    () =>
      props.sessionId && ready()
        ? { id: props.sessionId, tick: changeRequests.tick(props.sessionId) }
        : null,
    async ({ id }): Promise<ChangeRequestStatus | null> => {
      try {
        if (!refreshed.has(id)) {
          refreshed.add(id)
          return await refreshChangeRequest(id)
        }
        return await getChangeRequest(id)
      } catch {
        return null
      }
    }
  )
  const request = () => status()?.change_request ?? null

  return (
    <Show when={request()}>
      {(pr) => (
        <span class={styles.chip}>
          <a
            class={`${styles.link} ${styles[pr().state] ?? ''}`}
            href={pr().url}
            target="_blank"
            rel="noreferrer"
            title={`${pr().title} · ${STATE_LABEL[pr().state] ?? pr().state} · into ${pr().target_branch}`}
            data-testid="pull-request-chip"
          >
            <GitPullRequest size={13} aria-hidden="true" />
            <span>#{pr().number}</span>
            <span class={styles.state}>{STATE_LABEL[pr().state] ?? pr().state}</span>
          </a>
          <Show when={pr().state === 'merged' && props.sessionId ? props.sessionId : null}>
            {(id) => (
              <button
                type="button"
                class={styles.cleanUp}
                title="Remove the worktree and the local branch. The pull request is merged and the remote has every commit"
                data-testid="pull-request-clean-up"
                onClick={() =>
                  reporting(async () => {
                    await removeWorktree(id())
                    props.onChanged?.(id())
                  }, id())
                }
              >
                Clean up
              </button>
            )}
          </Show>
        </span>
      )}
    </Show>
  )
}
