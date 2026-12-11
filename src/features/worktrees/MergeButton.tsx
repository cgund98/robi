import { DropdownMenu } from '@kobalte/core/dropdown-menu'
import { For, Show } from 'solid-js'
import { Busy } from '../../components/ui/Spinner'

import type { MergeStrategy } from '../../api/worktrees'
import { Check, ChevronDown } from '../../components/ui/icons'
import styles from './MergeButton.module.css'

type Option = {
  value: MergeStrategy
  label: string
  describe: (commits: number, target: string) => string
}

function commitsText(commits: number): string {
  return commits === 1 ? 'The 1 commit' : `The ${commits} commits`
}

export const MERGE_OPTIONS: readonly Option[] = [
  {
    value: 'rebase',
    label: 'Rebase and merge',
    describe: (commits, target) =>
      `${commitsText(commits)} from this branch will be rebased and added to ${target}.`
  },
  {
    value: 'merge',
    label: 'Create a merge commit',
    describe: (_commits, target) =>
      `All commits from this branch will be added to ${target} via a merge commit.`
  },
  {
    value: 'squash',
    label: 'Squash and merge',
    describe: (commits, target) =>
      `${commitsText(commits)} from this branch will be combined into one commit on ${target}.`
  }
]

export function mergeLabel(strategy: MergeStrategy): string {
  return MERGE_OPTIONS.find((option) => option.value === strategy)?.label ?? 'Merge'
}

/**
 * A merge button with a chevron that picks the strategy, in one piece. The main
 * half merges with the strategy shown; the chevron opens the menu.
 */
export function MergeButton(props: {
  strategy: MergeStrategy
  target: string
  commits: number
  disabled: boolean
  busy: boolean
  onMerge: () => void
  onSelect: (strategy: MergeStrategy) => void
}) {
  return (
    <div class={styles.split}>
      <button
        type="button"
        class={styles.main}
        disabled={props.disabled}
        onClick={() => props.onMerge()}
        data-testid="merge-submit"
      >
        <Show when={props.busy} fallback={mergeLabel(props.strategy)}>
          <Busy>Merging…</Busy>
        </Show>
      </button>
      <DropdownMenu placement="bottom-end" gutter={4}>
        <DropdownMenu.Trigger
          class={styles.chevron}
          aria-label="Choose how to merge"
          disabled={props.busy}
          data-testid="merge-strategy-trigger"
        >
          <ChevronDown size={14} />
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content class={styles.menu} data-testid="merge-strategy-menu">
            <DropdownMenu.RadioGroup
              value={props.strategy}
              onChange={(next) => props.onSelect(next as MergeStrategy)}
            >
              <For each={MERGE_OPTIONS}>
                {(option) => (
                  <DropdownMenu.RadioItem
                    value={option.value}
                    class={styles.item}
                    closeOnSelect
                    data-testid={`merge-strategy-${option.value}`}
                  >
                    <span class={styles.check} aria-hidden="true">
                      <Show when={props.strategy === option.value}>
                        <Check size={14} />
                      </Show>
                    </span>
                    <span class={styles.text}>
                      <span class={styles.title}>{option.label}</span>
                      <span class={styles.description}>
                        {option.describe(props.commits, props.target || 'the target')}
                      </span>
                    </span>
                  </DropdownMenu.RadioItem>
                )}
              </For>
            </DropdownMenu.RadioGroup>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu>
    </div>
  )
}
