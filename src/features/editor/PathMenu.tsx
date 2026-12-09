import { DropdownMenu } from '@kobalte/core/dropdown-menu'
import { For, Show } from 'solid-js'

import { ChevronDown } from '../../components/ui/icons'
import { openLabel, otherEditors } from '../../state/editorStore'
import menuStyles from '../chat/ChoiceMenu.module.css'
import { openPath, reporting, revealInFileManager, revealLabel, type PathRef } from './open'
import styles from './PathLink.module.css'

/**
 * The secondary actions for one path: the other detected editors, the file
 * manager, the preview, and the clipboard. The click on the path itself is the
 * primary action, so it is not repeated here; for a markdown file that click is
 * the preview, so the resolved editor is listed instead.
 */
export function PathMenu(props: {
  target: PathRef
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Show the file in the in-app preview. Absent hides the item, as for a folder. */
  onPeek?: () => void
  label: string
  /** Also offer the resolved editor, for a path whose click opens the preview instead. */
  includeResolved?: boolean
}) {
  return (
    <DropdownMenu open={props.open} onOpenChange={props.onOpenChange} gutter={4}>
      <DropdownMenu.Trigger
        class={styles.more}
        aria-label={`More actions for ${props.label}`}
        data-path-menu=""
      >
        <ChevronDown size={11} aria-hidden="true" />
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class={menuStyles.panel}>
          <Show when={props.includeResolved}>
            <DropdownMenu.Item
              class={menuStyles.item}
              onSelect={() => reporting(() => openPath(props.target), props.target.sessionId)}
            >
              {openLabel()}
            </DropdownMenu.Item>
          </Show>
          <For each={otherEditors()}>
            {(editor) => (
              <DropdownMenu.Item
                class={menuStyles.item}
                onSelect={() =>
                  reporting(() => openPath(props.target, editor.id), props.target.sessionId)
                }
              >
                Open in {editor.name}
              </DropdownMenu.Item>
            )}
          </For>
          <DropdownMenu.Item
            class={menuStyles.item}
            onSelect={() =>
              reporting(() => revealInFileManager(props.target), props.target.sessionId)
            }
          >
            {revealLabel()}
          </DropdownMenu.Item>
          <Show when={props.onPeek}>
            {(peek) => (
              <DropdownMenu.Item class={menuStyles.item} onSelect={() => peek()()}>
                Peek
              </DropdownMenu.Item>
            )}
          </Show>
          <DropdownMenu.Item
            class={menuStyles.item}
            onSelect={() => void navigator.clipboard.writeText(props.target.path ?? '')}
          >
            Copy path
          </DropdownMenu.Item>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  )
}
