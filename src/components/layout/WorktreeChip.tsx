import { DropdownMenu } from '@kobalte/core/dropdown-menu'
import { createResource, createSignal, For, onMount, Show } from 'solid-js'

import { getWorktree, type Worktree } from '../../api/sessions'
import { editors, openLabel, otherEditors } from '../../state/editorStore'
import { worktrees } from '../../state/worktreeStore'
import { GONE_HINT, HOLDS_A_TREE, SHOWN, STATE_LABEL } from '../../features/worktrees/worktreeState'
import { openPath, reporting, revealInFileManager, revealLabel } from '../../features/editor/open'
import { RenameBranchDialog } from '../../features/worktrees/RenameBranchDialog'
import { ChangeBaseDialog } from '../../features/worktrees/ChangeBaseDialog'
import { CommitDialog, type CommitDialogMode } from '../../features/worktrees/CommitDialog'
import { syncWorktree, undoSquash } from '../../api/worktrees'
import { getChangeRequest, pushBranch } from '../../api/changeRequests'
import { changeRequests } from '../../state/changeRequestStore'
import { announceSync } from '../../state/statusNotes'
import {
  ChangeRequestDialog,
  type ChangeRequestDialogMode
} from '../../features/worktrees/ChangeRequestDialog'
import { ForcePushDialog } from '../../features/worktrees/ForcePushDialog'
import { Check, ChevronDown, ChevronRight, Clipboard, GitBranch } from '../ui/icons'
import styles from './WorktreeChip.module.css'

function tone(state: string): string {
  if (state === 'ready') {
    return styles.ready
  }
  if (state === 'setup_failed') {
    return styles.failed
  }
  if (!HOLDS_A_TREE.has(state)) {
    return styles.gone
  }
  return styles.pending
}

function plural(count: number, one: string, many: string): string {
  return `${count} ${count === 1 ? one : many}`
}

export type WorktreeChipProps = {
  sessionId: string | null
  worktree: Worktree | null | undefined
  /** Opens the environment panel; the window bar owns it. */
  onDetails?: () => void
  /** Called after the branch changed, so the session row is read again. */
  onChanged?: (sessionId: string) => void
}

/**
 * The open session's environment, in the window bar, while it has a worktree.
 * The trigger names the branch; the menu gives the branch and the change
 * counts, merge, a Git submenu (commit, squash, undo, sync, change base,
 * rename), and one row to open the tree: the resolved editor,
 * with the others and the file manager on its chevron. "More details" opens
 * the environment panel from the right edge, with the path, the base, and the
 * setup log. A removed or merged tree keeps the branch, dimmed, with
 * the row's note as the tooltip. A session in the workspace root shows a
 * plain "No worktree", with the reason as the tooltip.
 */
export function WorktreeChip(props: WorktreeChipProps) {
  const [open, setOpen] = createSignal(false)
  const [copied, setCopied] = createSignal<string | null>(null)
  const [renaming, setRenaming] = createSignal(false)
  const [committing, setCommitting] = createSignal<CommitDialogMode | null>(null)
  const [requesting, setRequesting] = createSignal<ChangeRequestDialogMode | null>(null)
  const [rebasing, setRebasing] = createSignal(false)
  // Git's words from a push refused as not a fast-forward.
  const [forcing, setForcing] = createSignal<string | null | undefined>(undefined)
  onMount(() => editors.ensure())
  // Read on each open: the counts change as the agent works.
  const holdsTree = () => Boolean(props.worktree && HOLDS_A_TREE.has(props.worktree.state))
  const [detail] = createResource(
    () => (open() && props.sessionId && holdsTree() ? props.sessionId : null),
    (id) => getWorktree(id)
  )

  // Where the branch stands on its remote, and the pull request, read on each
  // open with the counts.
  const [remote] = createResource(
    () => (open() && props.sessionId && props.worktree?.state === 'ready' ? props.sessionId : null),
    (id) => getChangeRequest(id).catch(() => null)
  )
  const openRequest = () => {
    const state = remote()?.change_request?.state
    return state === 'open' || state === 'draft'
  }
  const pushHint = () => {
    const status = remote()
    if (!status) {
      return undefined
    }
    if (!status.remote) {
      return 'This repository has no remote'
    }
    if (status.uncommitted > 0) {
      return 'Commit first'
    }
    if (status.pushed && status.ahead === 0) {
      return `Up to date with ${status.remote}`
    }
    return undefined
  }
  const forgeHint = () => {
    const status = remote()
    if (!status?.unavailable) {
      return undefined
    }
    return status.unavailable_fix
      ? `${status.unavailable}. Run \`${status.unavailable_fix}\``
      : status.unavailable
  }

  const changed = (id: string) => {
    changeRequests.bump(id)
    props.onChanged?.(id)
  }

  const push = (id: string) =>
    reporting(async () => {
      const result = await pushBranch(id)
      if (result.needs_force) {
        setForcing(result.message ?? null)
        return
      }
      changed(id)
    }, id)

  // Sync and undo answer at once; a conflict shows as the merge card above
  // the composer once the row is read again.
  const act = (id: string, action: () => Promise<unknown>) =>
    reporting(async () => {
      await action()
      changed(id)
    }, id)

  const copy = (key: string, text: string) => {
    void navigator.clipboard.writeText(text).then(() => {
      setCopied(key)
      setTimeout(() => setCopied((current) => (current === key ? null : current)), 1500)
    })
  }

  return (
    <>
      <Show when={props.worktree?.state === 'root' ? props.worktree : null}>
        {(worktree) => (
          <span
            class={styles.none}
            title={worktree().message ?? undefined}
            data-testid="worktree-none"
          >
            No worktree
          </span>
        )}
      </Show>
      <Show when={props.worktree && SHOWN.has(props.worktree.state) && props.worktree}>
        {(worktree) => (
          <DropdownMenu open={open()} onOpenChange={setOpen}>
            <DropdownMenu.Trigger
              class={`${styles.trigger} ${tone(worktree().state)}`}
              aria-label={`Environment: branch ${worktree().branch}, ${STATE_LABEL[worktree().state]}`}
              title={holdsTree() ? undefined : (worktree().message ?? GONE_HINT)}
              data-testid="worktree-chip"
            >
              <GitBranch size={13} aria-hidden="true" />
              <span class={styles.name}>{worktree().branch}</span>
              <ChevronDown size={11} class={styles.chevron} aria-hidden="true" />
            </DropdownMenu.Trigger>
            <DropdownMenu.Portal>
              <DropdownMenu.Content class={styles.panel} data-testid="worktree-menu">
                <div class={styles.heading}>
                  <span>Worktree</span>
                  <span class={tone(worktree().state)}>{STATE_LABEL[worktree().state]}</span>
                </div>

                <Field
                  label="Branch"
                  value={worktree().branch}
                  copied={copied() === 'branch'}
                  onCopy={() => copy('branch', worktree().branch)}
                />
                <Show when={detail()}>
                  {(info) => (
                    <Field
                      label="Changes"
                      // Short, to fit one line; the panel spells it out.
                      value={`${plural(info().commits, 'commit', 'commits')} · ${info().uncommitted} uncommitted`}
                    />
                  )}
                </Show>
                <Show when={worktree().message ?? (holdsTree() ? null : GONE_HINT)}>
                  {(message) => <p class={styles.message}>{message()}</p>}
                </Show>

                <DropdownMenu.Separator class={styles.separator} />
                <DropdownMenu.Item
                  class={`${styles.item} ${styles.withChevron}`}
                  onSelect={() => props.onDetails?.()}
                  data-testid="worktree-details"
                >
                  <span>More details</span>
                  <ChevronRight size={12} aria-hidden="true" />
                </DropdownMenu.Item>
                <Show
                  when={
                    props.sessionId && worktree().state === 'ready' && !worktree().merge_target
                      ? props.sessionId
                      : null
                  }
                >
                  {(id) => (
                    <>
                      <DropdownMenu.Item
                        class={styles.item}
                        onSelect={() => worktrees.openMerge(id())}
                      >
                        Merge into branch…
                      </DropdownMenu.Item>
                      {/* The branch's other git actions, on hover, so the menu
                          stays short. */}
                      <DropdownMenu.Sub gutter={4}>
                        <DropdownMenu.SubTrigger
                          class={`${styles.item} ${styles.withChevron}`}
                          data-testid="worktree-git"
                        >
                          <span>Git</span>
                          <ChevronRight size={12} aria-hidden="true" />
                        </DropdownMenu.SubTrigger>
                        <DropdownMenu.Portal>
                          <DropdownMenu.SubContent
                            class={styles.subPanel}
                            data-testid="worktree-git-menu"
                          >
                            <DropdownMenu.Item
                              class={styles.item}
                              disabled={(detail()?.uncommitted ?? 0) === 0}
                              title={
                                (detail()?.uncommitted ?? 0) === 0 ? 'Nothing to commit' : undefined
                              }
                              onSelect={() => setCommitting('commit')}
                              data-testid="worktree-commit"
                            >
                              {detail()?.uncommitted
                                ? `Commit (${detail()?.uncommitted})`
                                : 'Commit'}
                            </DropdownMenu.Item>
                            <Show when={(detail()?.commits ?? 0) >= 2}>
                              <DropdownMenu.Item
                                class={styles.item}
                                onSelect={() => setCommitting('squash')}
                                data-testid="worktree-squash"
                              >
                                Squash
                              </DropdownMenu.Item>
                            </Show>
                            <Show when={detail()?.undo_available}>
                              <DropdownMenu.Item
                                class={styles.item}
                                onSelect={() => act(id(), () => undoSquash(id()))}
                                data-testid="worktree-undo-squash"
                              >
                                Undo squash
                              </DropdownMenu.Item>
                            </Show>
                            <DropdownMenu.Item
                              class={styles.item}
                              onSelect={() =>
                                act(id(), async () => announceSync(await syncWorktree(id())))
                              }
                              data-testid="worktree-sync"
                            >
                              Sync with base
                            </DropdownMenu.Item>
                            <DropdownMenu.Item
                              class={styles.item}
                              onSelect={() => setRebasing(true)}
                              data-testid="worktree-change-base"
                            >
                              Change base…
                            </DropdownMenu.Item>
                            <DropdownMenu.Separator class={styles.separator} />
                            <DropdownMenu.Item
                              class={styles.item}
                              disabled={Boolean(pushHint())}
                              title={pushHint()}
                              onSelect={() => push(id())}
                              data-testid="worktree-push"
                            >
                              {remote()?.ahead ? `Push (${remote()?.ahead})` : 'Push'}
                            </DropdownMenu.Item>
                            <Show when={!openRequest()}>
                              <DropdownMenu.Item
                                class={styles.item}
                                disabled={!remote() || Boolean(forgeHint())}
                                title={forgeHint()}
                                onSelect={() => setRequesting('open')}
                                data-testid="worktree-open-pr"
                              >
                                Open {remote()?.noun ?? 'pull request'}…
                              </DropdownMenu.Item>
                              <DropdownMenu.Item
                                class={styles.item}
                                disabled={!remote() || Boolean(forgeHint())}
                                title={forgeHint()}
                                onSelect={() => setRequesting('link')}
                                data-testid="worktree-link-pr"
                              >
                                Link {remote()?.noun ?? 'pull request'}…
                              </DropdownMenu.Item>
                            </Show>
                            {/* A branch that existed before the session is the
                                user's and keeps its name. The server also
                                refuses a pushed one. */}
                            <Show when={worktree().branch_source !== 'existing'}>
                              <DropdownMenu.Item
                                class={styles.item}
                                onSelect={() => setRenaming(true)}
                                data-testid="rename-branch"
                              >
                                Rename branch
                              </DropdownMenu.Item>
                            </Show>
                          </DropdownMenu.SubContent>
                        </DropdownMenu.Portal>
                      </DropdownMenu.Sub>
                    </>
                  )}
                </Show>
                <Show when={props.sessionId}>
                  {(id) => (
                    // One row: the label opens the resolved editor, and the
                    // chevron, on hover, lists the other editors and the file
                    // manager.
                    <div class={styles.splitRow}>
                      <DropdownMenu.Item
                        class={`${styles.item} ${styles.splitMain}`}
                        onSelect={() => reporting(() => openPath({ sessionId: id() }), id())}
                      >
                        {openLabel()}
                      </DropdownMenu.Item>
                      <DropdownMenu.Sub gutter={4}>
                        <DropdownMenu.SubTrigger
                          class={`${styles.item} ${styles.splitChevron}`}
                          aria-label="Open in another app"
                          data-testid="open-in-more"
                        >
                          <ChevronRight size={12} aria-hidden="true" />
                        </DropdownMenu.SubTrigger>
                        <DropdownMenu.Portal>
                          <DropdownMenu.SubContent class={styles.subPanel}>
                            <For each={otherEditors()}>
                              {(editor) => (
                                <DropdownMenu.Item
                                  class={styles.item}
                                  onSelect={() =>
                                    reporting(() => openPath({ sessionId: id() }, editor.id), id())
                                  }
                                >
                                  {editor.name}
                                </DropdownMenu.Item>
                              )}
                            </For>
                            <DropdownMenu.Item
                              class={styles.item}
                              onSelect={() =>
                                reporting(() => revealInFileManager({ sessionId: id() }), id())
                              }
                            >
                              {revealLabel()}
                            </DropdownMenu.Item>
                          </DropdownMenu.SubContent>
                        </DropdownMenu.Portal>
                      </DropdownMenu.Sub>
                    </div>
                  )}
                </Show>
              </DropdownMenu.Content>
            </DropdownMenu.Portal>
          </DropdownMenu>
        )}
      </Show>
      <Show when={committing() && props.sessionId ? props.sessionId : null}>
        {(id) => (
          <CommitDialog
            sessionId={id()}
            mode={committing() ?? 'commit'}
            onClose={() => setCommitting(null)}
            onChanged={changed}
          />
        )}
      </Show>
      <Show
        when={
          requesting() && props.sessionId && remote()
            ? { id: props.sessionId, status: remote()! }
            : null
        }
      >
        {(target) => (
          <ChangeRequestDialog
            sessionId={target().id}
            mode={requesting() ?? 'open'}
            status={target().status}
            onClose={() => setRequesting(null)}
            onChanged={() => changed(target().id)}
          />
        )}
      </Show>
      <Show when={forcing() !== undefined && props.sessionId ? props.sessionId : null}>
        {(id) => (
          <ForcePushDialog
            sessionId={id()}
            branch={remote()?.branch ?? props.worktree?.branch ?? ''}
            remote={remote()?.remote ?? 'origin'}
            message={forcing() ?? null}
            onClose={() => setForcing(undefined)}
            onPushed={() => changed(id())}
          />
        )}
      </Show>
      <Show when={rebasing() && props.sessionId && props.worktree ? props.sessionId : null}>
        {(id) => (
          <ChangeBaseDialog
            sessionId={id()}
            base={props.worktree?.base_ref ?? ''}
            onClose={() => setRebasing(false)}
            onChanged={() => changed(id())}
          />
        )}
      </Show>
      <Show when={renaming() && props.sessionId && props.worktree ? props.sessionId : null}>
        {(id) => (
          <RenameBranchDialog
            sessionId={id()}
            branch={props.worktree?.branch ?? ''}
            onClose={() => setRenaming(false)}
          />
        )}
      </Show>
    </>
  )
}

/**
 * One labelled fact. With `onCopy`, a clipboard button ends the row; it is a
 * menu item, so arrow keys reach it, and it keeps the menu open.
 */
function Field(props: {
  label: string
  value: string
  onCopy?: () => void
  copied?: boolean
  copyLabel?: string
}) {
  return (
    <div class={styles.field}>
      <span class={styles.label}>{props.label}</span>
      <span class={styles.value} title={props.value}>
        {props.value}
      </span>
      <Show when={props.onCopy}>
        {(onCopy) => (
          <DropdownMenu.Item
            class={styles.copy}
            closeOnSelect={false}
            onSelect={() => onCopy()()}
            aria-label={props.copyLabel ?? `Copy ${props.label.toLowerCase()}`}
            title={
              props.copied ? 'Copied' : (props.copyLabel ?? `Copy ${props.label.toLowerCase()}`)
            }
          >
            <Show when={props.copied} fallback={<Clipboard size={13} aria-hidden="true" />}>
              <Check size={13} aria-hidden="true" />
            </Show>
          </DropdownMenu.Item>
        )}
      </Show>
    </div>
  )
}
