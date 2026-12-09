import { isTauri } from '@tauri-apps/api/core'
import { DropdownMenu } from '@kobalte/core/dropdown-menu'
import { openPath } from '@tauri-apps/plugin-opener'
import { createResource, createSignal, Show } from 'solid-js'

import { getWorktree, type Worktree } from '../../api/sessions'
import { Check, ChevronDown, Clipboard, GitBranch } from '../ui/icons'
import styles from './WorktreeChip.module.css'

/** States that have a branch worth naming. `root` and `removed` do not. */
const SHOWN = new Set(['preparing', 'awaiting_setup', 'ready', 'setup_failed'])

const STATE_LABEL: Record<string, string> = {
  preparing: 'Setting up',
  awaiting_setup: 'Waiting for approval',
  ready: 'Ready',
  setup_failed: 'Setup failed'
}

function tone(state: string): string {
  if (state === 'ready') {
    return styles.ready
  }
  if (state === 'setup_failed') {
    return styles.failed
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
 * counts, and the setup log, each one copyable.
 */
export function WorktreeChip(props: WorktreeChipProps) {
  const [open, setOpen] = createSignal(false)
  const [copied, setCopied] = createSignal<string | null>(null)
  // Read on each open: the counts change as the agent works.
  const [detail] = createResource(
    () => (open() && props.sessionId ? props.sessionId : null),
    (id) => getWorktree(id)
  )

  const copy = (key: string, text: string) => {
    void navigator.clipboard.writeText(text).then(() => {
      setCopied(key)
      setTimeout(() => setCopied((current) => (current === key ? null : current)), 1500)
    })
  }

  return (
    <Show when={props.worktree && SHOWN.has(props.worktree.state) && props.worktree}>
      {(worktree) => (
        <DropdownMenu open={open()} onOpenChange={setOpen}>
          <DropdownMenu.Trigger
            class={`${styles.trigger} ${tone(worktree().state)}`}
            aria-label={`Environment: branch ${worktree().branch}, ${STATE_LABEL[worktree().state]}`}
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
              <Field
                label="Path"
                value={worktree().path}
                copied={copied() === 'path'}
                onCopy={() => copy('path', worktree().path)}
              />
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
              <Show when={worktree().message}>
                {(message) => <p class={styles.message}>{message()}</p>}
              </Show>

              <Show when={isTauri()}>
                <DropdownMenu.Separator class={styles.separator} />
                <DropdownMenu.Item
                  class={styles.item}
                  onSelect={() => void openPath(worktree().path).catch(() => {})}
                >
                  Open folder
                </DropdownMenu.Item>
              </Show>
            </DropdownMenu.Content>
          </DropdownMenu.Portal>
        </DropdownMenu>
      )}
    </Show>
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
