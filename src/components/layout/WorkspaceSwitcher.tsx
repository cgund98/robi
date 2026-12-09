import { DropdownMenu } from '@kobalte/core/dropdown-menu'
import { useNavigate } from '@solidjs/router'
import { ChevronDown, Folder, FolderOpen } from '../ui/icons'
import { createMemo, createSignal, For, Show } from 'solid-js'

import styles from './WorkspaceSwitcher.module.css'
import { filterWorkspaces } from './workspaceFilter'
import { orderByRecentUse, workspaces } from '../../state/workspaceStore'

const MENU_LIMIT = 8

/**
 * The active workspace, with a dropdown of the others.
 *
 * The sidebar's full-width row. Adding a workspace is the workspaces page's job,
 * so this menu switches and nothing more.
 */
export function WorkspaceSwitcher() {
  const navigate = useNavigate()
  const [query, setQuery] = createSignal('')
  let filterInput: HTMLInputElement | undefined

  const ordered = () => orderByRecentUse(workspaces.workspaces, workspaces.recentWorkspaceIds)
  const active = () =>
    workspaces.workspaces.find((workspace) => workspace.id === workspaces.activeWorkspaceId) ?? null
  // The cap applies after the filter, so a narrow query can reach any workspace.
  const shown = createMemo(() => filterWorkspaces(ordered(), query()).slice(0, MENU_LIMIT))

  return (
    <div class={styles.switcher}>
      <DropdownMenu onOpenChange={(open) => (!open ? setQuery('') : undefined)}>
        <DropdownMenu.Trigger
          class={styles.summary}
          aria-label={`Workspace: ${active()?.name ?? 'choose one'}`}
        >
          <FolderIcon open={active() !== null} />
          <span class={styles.name}>{active()?.name ?? 'Choose a workspace'}</span>
          <span class={styles.chevron} aria-hidden="true">
            <ChevronDown size={12} />
          </span>
        </DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content
            class={styles.panel}
            onOpenAutoFocus={(event) => {
              event.preventDefault()
              filterInput?.focus()
            }}
          >
            <input
              ref={(element) => {
                filterInput = element
              }}
              class={styles.filter}
              type="search"
              value={query()}
              placeholder="Filter workspaces"
              aria-label="Filter workspaces"
              autocomplete="off"
              onInput={(event) => setQuery(event.currentTarget.value)}
              // Keep typing in the field: the menu's typeahead and arrow keys
              // would otherwise jump the highlight out from under it. Escape
              // still reaches the layer that closes the menu.
              onKeyDown={(event) => {
                if (event.key !== 'Escape') {
                  event.stopPropagation()
                }
              }}
            />
            <DropdownMenu.Separator class={styles.separator} />
            <DropdownMenu.RadioGroup
              value={workspaces.activeWorkspaceId ?? ''}
              onChange={(id) => void workspaces.selectWorkspace(id)}
            >
              <For each={shown()}>
                {(workspace) => (
                  <DropdownMenu.RadioItem
                    value={workspace.id}
                    class={styles.item}
                    title={workspace.root}
                    // Kobalte leaves a radio item open by default; switching a
                    // workspace is the menu's only job, so close on it.
                    closeOnSelect
                  >
                    <FolderIcon open={workspace.id === workspaces.activeWorkspaceId} />
                    <span class={styles.itemCopy}>
                      <span class={styles.itemName}>{workspace.name}</span>
                      <span class={styles.itemRoot}>{workspace.root}</span>
                    </span>
                  </DropdownMenu.RadioItem>
                )}
              </For>
            </DropdownMenu.RadioGroup>
            <Show when={shown().length === 0}>
              <p class={styles.empty}>No workspaces match.</p>
            </Show>
            <DropdownMenu.Separator class={styles.separator} />
            <DropdownMenu.Item
              class={styles.action}
              as="a"
              href="#/workspaces"
              onSelect={() => navigate('/workspaces')}
            >
              Manage workspaces…
            </DropdownMenu.Item>
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu>
    </div>
  )
}

function FolderIcon(props: { open?: boolean }) {
  return props.open ? (
    <FolderOpen class={styles.folder} size={14} aria-hidden="true" />
  ) : (
    <Folder class={styles.folder} size={14} aria-hidden="true" />
  )
}
