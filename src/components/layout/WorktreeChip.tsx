import { DropdownMenu } from '@kobalte/core/dropdown-menu'
import { createResource, createSignal, For, onMount, Show } from 'solid-js'

import { getWorktree, type Worktree } from '../../api/sessions'
import { editors, openLabel, otherEditors } from '../../state/editorStore'
import { worktrees } from '../../state/worktreeStore'
import { openPath, reporting, revealInFileManager, revealLabel } from '../../features/editor/open'
import { RenameBranchDialog } from '../../features/worktrees/RenameBranchDialog'
import { Check, ChevronDown, ChevronRight, Clipboard, GitBranch } from '../ui/icons'
import styles from './WorktreeChip.module.css'

/** States with a tree on disk, or on its way there. */
const HOLDS_A_TREE = new Set(['preparing', 'awaiting_setup', 'ready', 'setup_failed', 'removing'])
/** States with a branch worth naming. `removed` and `merged` show it dimmed. */
const SHOWN = new Set([...HOLDS_A_TREE, 'removed', 'merged'])

const GONE_HINT = 'Worktree removed; sending another message recreates it'

const STATE_LABEL: Record<string, string> = {
  preparing: 'Setting up',
  awaiting_setup: 'Waiting for approval',
  ready: 'Ready',
  setup_failed: 'Setup failed',
  removing: 'Removing',
  removed: 'Removed',
  merged: 'Merged'
}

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
}

/**
 * The open session's environment, in the window bar, while it has a worktree.
 * The trigger names the branch; the menu gives the path, the base, the change
 * counts, and the setup log, each one copyable, and opens the worktrees list
 * and the merge dialog. A removed or merged tree keeps the branch, dimmed, with
 * the row's note as the tooltip. A session in the workspace root shows a
 * plain "No worktree", with the reason as the tooltip.
 */
export function WorktreeChip(props: WorktreeChipProps) {
  const [open, setOpen] = createSignal(false)
  const [copied, setCopied] = createSignal<string | null>(null)
  const [renaming, setRenaming] = createSignal(false)
  onMount(() => editors.ensure())
  // Read on each open: the counts change as the agent works.
  const holdsTree = () => Boolean(props.worktree && HOLDS_A_TREE.has(props.worktree.state))
  const [detail] = createResource(
    () => (open() && props.sessionId && holdsTree() ? props.sessionId : null),
    (id) => getWorktree(id)
  )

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
                <Show when={holdsTree()}>
                  <Field
                    label="Path"
                    value={worktree().path}
                    copied={copied() === 'path'}
                    onCopy={() => copy('path', worktree().path)}
                  />
                </Show>
                <Field
                  label="Base"
                  value={`${worktree().base_ref} @ ${worktree().base.slice(0, 8)}`}
                  copied={copied() === 'base'}
                  onCopy={() => copy('base', worktree().base)}
                  copyLabel="Copy base commit"
                />
                <Show when={detail()}>
                  {(info) => (
                    <Field
                      label="Changes"
                      value={`${plural(info().commits, 'commit', 'commits')} on the branch, ${plural(
                        info().uncommitted,
                        'uncommitted file',
                        'uncommitted files'
                      )}`}
                    />
                  )}
                </Show>
                <Show when={detail()?.log_path}>
                  {(log) => (
                    <Field
                      label="Setup log"
                      value={log()}
                      copied={copied() === 'log'}
                      onCopy={() => copy('log', log())}
                    />
                  )}
                </Show>
                <Show when={worktree().message ?? (holdsTree() ? null : GONE_HINT)}>
                  {(message) => <p class={styles.message}>{message()}</p>}
                </Show>

                <DropdownMenu.Separator class={styles.separator} />
                <DropdownMenu.Item class={styles.item} onSelect={() => worktrees.openList()}>
                  Worktrees…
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
                        Merge…
                      </DropdownMenu.Item>
                      {/* A branch that existed before the session is the user's
                          and keeps its name. The server also refuses a pushed one. */}
                      <Show when={worktree().branch_source !== 'existing'}>
                        <DropdownMenu.Item
                          class={styles.item}
                          onSelect={() => setRenaming(true)}
                          data-testid="rename-branch"
                        >
                          Rename branch…
                        </DropdownMenu.Item>
                      </Show>
                    </>
                  )}
                </Show>
                <Show when={props.sessionId}>
                  {(id) => (
                    <>
                      <DropdownMenu.Item
                        class={styles.item}
                        onSelect={() => reporting(() => openPath({ sessionId: id() }), id())}
                      >
                        {openLabel()}
                      </DropdownMenu.Item>
                      <DropdownMenu.Sub>
                        <DropdownMenu.SubTrigger class={`${styles.item} ${styles.subTrigger}`}>
                          <span>Open in…</span>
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
                    </>
                  )}
                </Show>
              </DropdownMenu.Content>
            </DropdownMenu.Portal>
          </DropdownMenu>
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
