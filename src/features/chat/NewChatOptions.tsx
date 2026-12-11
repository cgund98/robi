import { Popover } from '@kobalte/core/popover'
import { Show } from 'solid-js'

import type { SandboxChoice } from '../../api/sessions'
import { ChevronDown, GitBranch } from '../../components/ui/icons'
import { SandboxMenu } from '../sandbox/SandboxMenu'
import styles from './NewChatOptions.module.css'

export type NewChatWorktree = {
  on: boolean
  onToggle: (on: boolean) => void
  /**
   * The switch is forced on and cannot be turned off, because the chosen
   * sandbox cannot run without a worktree. `lockedReason` says which.
   */
  locked?: boolean
  lockedReason?: string
  /** The branch name typed for the new chat. Empty lets robi name it. */
  branch: string
  onBranchInput: (name: string) => void
}

export type NewChatOptionsProps = {
  /** The sandbox menu. Always shown: every chat runs in one. */
  sandbox: {
    workspaceId: string | null
    value: SandboxChoice
    onSelect: (choice: SandboxChoice) => void
  }
  /** The worktree menu. Absent when the workspace has no worktrees. */
  worktree?: NewChatWorktree
  disabled?: boolean
}

/**
 * Where a new chat will run, chosen before its first message: the sandbox menu
 * and the worktree menu. Sits between the greeting and the composer, and only
 * there: once a chat has a row none of these move.
 */
export function NewChatOptions(props: NewChatOptionsProps) {
  return (
    <div class={styles.row} data-testid="new-chat-options">
      <SandboxMenu
        workspaceId={props.sandbox.workspaceId}
        value={props.sandbox.value}
        onSelect={props.sandbox.onSelect}
        disabled={props.disabled}
      />
      <Show when={props.worktree}>
        {(worktree) => <WorktreeMenu worktree={worktree()} disabled={props.disabled} />}
      </Show>
    </div>
  )
}

/**
 * The worktree switch and the branch name, in one dropdown. A popover rather
 * than a menu, so the text field takes every key it is typed.
 */
function WorktreeMenu(props: { worktree: NewChatWorktree; disabled?: boolean }) {
  const branchId = 'new-chat-branch'
  const summary = () => {
    if (!props.worktree.on) {
      return 'Off'
    }
    return props.worktree.branch.trim() || 'On'
  }
  return (
    <Popover placement="bottom-start" gutter={4}>
      <Popover.Trigger
        class={styles.trigger}
        aria-label={`Worktree: ${summary()}`}
        disabled={props.disabled}
        data-testid="worktree-menu-trigger"
      >
        <GitBranch size={12} aria-hidden="true" />
        <span class={styles.triggerLabel}>Worktree · {summary()}</span>
        <ChevronDown size={12} class={styles.chevron} aria-hidden="true" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content class={styles.panel} data-testid="worktree-menu">
          <button
            type="button"
            class={styles.switchRow}
            role="switch"
            aria-checked={props.worktree.on}
            aria-disabled={props.worktree.locked ? 'true' : undefined}
            disabled={props.disabled || props.worktree.locked}
            onClick={() => props.worktree.onToggle(!props.worktree.on)}
            data-testid="worktree-toggle"
            data-locked={props.worktree.locked ? 'true' : undefined}
          >
            <span class={styles.switchCopy}>
              <span class={styles.switchLabel}>Own worktree</span>
              <span class={styles.switchDetail}>
                {props.worktree.locked
                  ? (props.worktree.lockedReason ?? 'Chat needs its own worktree')
                  : props.worktree.on
                    ? 'Chat gets its own worktree and branch'
                    : 'Chat works in the workspace root'}
              </span>
            </span>
            <span class={styles.track} aria-hidden="true">
              <span class={styles.thumb} />
            </span>
          </button>
          <label class={styles.branch} for={branchId}>
            <span class={styles.branchLabel}>Branch name</span>
            <input
              id={branchId}
              class={styles.branchInput}
              type="text"
              value={props.worktree.branch}
              placeholder="Generated if empty"
              autocomplete="off"
              spellcheck={false}
              disabled={props.disabled || !props.worktree.on}
              data-testid="worktree-branch"
              onInput={(event) => props.worktree.onBranchInput(event.currentTarget.value)}
            />
            <span class={styles.branchHint}>
              {props.worktree.on
                ? 'Used exactly as typed, for example ENG-123. An existing branch is checked out.'
                : 'Turn the worktree on to name its branch.'}
            </span>
          </label>
        </Popover.Content>
      </Popover.Portal>
    </Popover>
  )
}
