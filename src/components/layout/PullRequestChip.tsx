import { DropdownMenu } from '@kobalte/core/dropdown-menu'
import { createEffect, createResource, createSignal, on, Show } from 'solid-js'

import {
  getChangeRequest,
  refreshChangeRequest,
  type ChangeRequestStatus
} from '../../api/changeRequests'
import type { Worktree } from '../../api/sessions'
import { removeWorktree } from '../../api/worktrees'
import { reporting } from '../../features/editor/open'
import { FeedbackPanel } from '../../features/worktrees/FeedbackPanel'
import { changeRequests } from '../../state/changeRequestStore'
import { ChevronDown, ChevronRight, GitPullRequest } from '../ui/icons'
import menu from './WorktreeChip.module.css'
import styles from './PullRequestChip.module.css'

/** Sessions whose pull request was asked of the forge since this window opened. */
const refreshed = new Set<string>()

const STATE_LABEL: Record<string, string> = {
  draft: 'Draft',
  open: 'Open',
  merged: 'Merged',
  closed: 'Closed'
}

const FORGE_LABEL: Record<string, string> = { github: 'GitHub' }

export type PullRequestChipProps = {
  sessionId: string | null
  worktree: Worktree | null | undefined
  /** Called after Clean up, a commit, or a push, so the session row is read again. */
  onChanged?: (sessionId: string) => void
}

/**
 * The open session's pull request, in the window bar beside the branch: its
 * number, state, and the count of new review feedback, as a menu like the
 * branch chip's. The menu names the title and target, and offers **Feedback**
 * while it is open or a draft (the feedback panel), **Open in GitHub**, and,
 * once merged, **Clean up**: remove the tree and the local branch.
 *
 * The first read for a session asks the forge for the state (and links an
 * open pull request the branch already has); later reads follow
 * `robi.session.v1.change_request` frames.
 */
export function PullRequestChip(props: PullRequestChipProps) {
  const ready = () => props.worktree?.state === 'ready'
  // Each read lands in the store under its own session, and the chip draws
  // the store's entry for the open session. A switch back draws the last
  // status at once while the fresh read is in flight; a session never read
  // shows nothing, so another chat's pull request never appears here.
  createResource(
    () =>
      props.sessionId && ready()
        ? { id: props.sessionId, tick: changeRequests.tick(props.sessionId) }
        : null,
    async ({ id }) => {
      try {
        let status: ChangeRequestStatus
        if (!refreshed.has(id)) {
          refreshed.add(id)
          status = await refreshChangeRequest(id)
        } else {
          status = await getChangeRequest(id)
        }
        changeRequests.remember(id, status)
      } catch {
        // Keep the last status: the next frame or switch reads again.
      }
      return true
    }
  )
  const status = () =>
    props.sessionId && ready() ? (changeRequests.status(props.sessionId) ?? null) : null
  const request = () => status()?.change_request ?? null
  const isOpen = () => ['open', 'draft'].includes(request()?.state ?? '')
  const fresh = () => (isOpen() ? (status()?.feedback_new ?? 0) : 0)
  const forgeName = () => FORGE_LABEL[request()?.forge ?? ''] ?? request()?.host ?? 'the forge'
  const [open, setOpen] = createSignal(false)
  const [reading, setReading] = createSignal(false)
  // A switch to another chat closes the menu and the panel.
  createEffect(
    on(
      () => props.sessionId,
      () => {
        setOpen(false)
        setReading(false)
      },
      { defer: true }
    )
  )

  // The panel reports the new count as it changes, so the badge follows a
  // dismiss or send at once, before the frame's read lands. Only for the
  // session the panel was opened for.
  const setFresh = (sessionId: string, count: number) => {
    const current = changeRequests.status(sessionId)
    if (current && current.feedback_new !== count) {
      changeRequests.remember(sessionId, { ...current, feedback_new: count })
    }
  }

  return (
    <Show when={request()}>
      {(pr) => (
        <>
          <DropdownMenu open={open()} onOpenChange={setOpen}>
            <DropdownMenu.Trigger
              class={`${menu.trigger} ${styles.trigger} ${styles[pr().state] ?? ''}`}
              aria-label={`Pull request #${pr().number}, ${STATE_LABEL[pr().state] ?? pr().state}${
                fresh() > 0 ? `, ${fresh()} new feedback` : ''
              }`}
              data-testid="pull-request-chip"
            >
              <GitPullRequest size={13} aria-hidden="true" />
              <span>#{pr().number}</span>
              <span class={styles.state}>{STATE_LABEL[pr().state] ?? pr().state}</span>
              <Show when={fresh() > 0}>
                <span class={styles.count} data-testid="pull-request-feedback-count">
                  {fresh()}
                </span>
              </Show>
              <ChevronDown size={11} class={menu.chevron} aria-hidden="true" />
            </DropdownMenu.Trigger>
            <DropdownMenu.Portal>
              <DropdownMenu.Content class={menu.panel} data-testid="pull-request-menu">
                <div class={menu.heading}>
                  <span>Pull request #{pr().number}</span>
                  <span class={pr().state === 'merged' ? styles.accent : ''}>
                    {STATE_LABEL[pr().state] ?? pr().state}
                  </span>
                </div>
                <p class={styles.title}>{pr().title}</p>
                <p class={menu.message}>
                  {pr().source_branch} into {pr().target_branch}
                </p>
                <DropdownMenu.Separator class={menu.separator} />
                <Show when={isOpen()}>
                  <DropdownMenu.Item
                    class={`${menu.item} ${menu.withChevron}`}
                    onSelect={() => setReading(true)}
                    data-testid="pull-request-feedback"
                  >
                    <span>Feedback</span>
                    <span class={styles.itemEnd}>
                      <Show when={fresh() > 0}>
                        <span class={styles.count}>{fresh()} new</span>
                      </Show>
                      <ChevronRight size={12} aria-hidden="true" />
                    </span>
                  </DropdownMenu.Item>
                </Show>
                <DropdownMenu.Item
                  as="a"
                  class={menu.item}
                  href={pr().url}
                  target="_blank"
                  rel="noreferrer"
                  data-testid="pull-request-open"
                >
                  Open in {forgeName()}
                </DropdownMenu.Item>
                <Show when={pr().state === 'merged' && props.sessionId ? props.sessionId : null}>
                  {(id) => (
                    <DropdownMenu.Item
                      class={menu.item}
                      title="Remove the worktree and the local branch. The pull request is merged and the remote has every commit"
                      data-testid="pull-request-clean-up"
                      onSelect={() =>
                        reporting(async () => {
                          await removeWorktree(id())
                          props.onChanged?.(id())
                        }, id())
                      }
                    >
                      Clean up
                    </DropdownMenu.Item>
                  )}
                </Show>
              </DropdownMenu.Content>
            </DropdownMenu.Portal>
          </DropdownMenu>
          {/* Keyed: a new session mounts a new panel, never the old one's. */}
          <Show when={reading() && props.sessionId && status() ? props.sessionId : null} keyed>
            {(id) => (
              <FeedbackPanel
                sessionId={id}
                status={status()!}
                onClose={() => setReading(false)}
                onChanged={props.onChanged}
                onCount={(count) => setFresh(id, count)}
              />
            )}
          </Show>
        </>
      )}
    </Show>
  )
}
