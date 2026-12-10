import { DropdownMenu } from '@kobalte/core/dropdown-menu'
import { createResource, For, Show } from 'solid-js'

import { getWorkspaceSandbox } from '../../api/sandbox'
import type { SandboxChoice } from '../../api/sessions'
import { ChevronDown } from '../../components/ui/icons'
import styles from './SandboxMenu.module.css'

const MECHANISMS: { value: SandboxChoice; label: string }[] = [
  { value: 'os', label: 'OS' },
  { value: 'container', label: 'Container' },
  { value: 'microvm', label: 'MicroVM' }
]

const LABELS: Record<SandboxChoice, string> = {
  default: 'Default',
  os: 'OS',
  container: 'Container',
  microvm: 'MicroVM'
}

/** Where the Default value would come from, for the second line of the item. */
function defaultDetail(sandbox: {
  global: string
  declared?: string | null
  granted: boolean
  error?: string | null
}): string {
  if (sandbox.error) {
    return 'sandbox.toml could not be read'
  }
  if (sandbox.declared) {
    return sandbox.granted
      ? `sandbox.toml · ${sandbox.declared}`
      : `sandbox.toml · ${sandbox.declared}, needs approval`
  }
  return `Settings · ${sandbox.global}`
}

/**
 * The sandbox a new chat asks for.
 *
 * Shown only while the chat has no row: the value is stored once and does not
 * change, so a session that exists reads its own sandbox instead.
 */
export function SandboxMenu(props: {
  workspaceId: string | null
  value: SandboxChoice
  onSelect: (choice: SandboxChoice) => void
  disabled?: boolean
}) {
  const [sandbox, { refetch }] = createResource(
    () => props.workspaceId,
    (id) => getWorkspaceSandbox(id)
  )

  const label = () => {
    const choice = props.value
    if (choice !== 'default') {
      return `Sandbox · ${LABELS[choice]}`
    }
    return `Sandbox · ${LABELS.default}`
  }

  return (
    <DropdownMenu>
      <DropdownMenu.Trigger
        class={styles.trigger}
        aria-label="Sandbox"
        disabled={props.disabled}
        onClick={() => void refetch()}
      >
        <span class={styles.label}>{label()}</span>
        <span class={styles.chevron} aria-hidden="true">
          <ChevronDown size={12} />
        </span>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content class={styles.panel}>
          <DropdownMenu.RadioGroup
            value={props.value}
            onChange={(next) => props.onSelect(next as SandboxChoice)}
          >
            <DropdownMenu.RadioItem value="default" class={styles.item} closeOnSelect>
              <span class={styles.itemLabel}>Default</span>
              <span class={styles.itemDetail}>
                <Show when={sandbox()} fallback="Reading the workspace…">
                  {(resolved) => defaultDetail(resolved())}
                </Show>
              </span>
            </DropdownMenu.RadioItem>
            <For each={MECHANISMS}>
              {(mechanism) => (
                <DropdownMenu.RadioItem value={mechanism.value} class={styles.item} closeOnSelect>
                  <span class={styles.itemLabel}>{mechanism.label}</span>
                </DropdownMenu.RadioItem>
              )}
            </For>
          </DropdownMenu.RadioGroup>
          <p class={styles.note}>
            Fixed once the chat starts. A different sandbox means a new chat.
          </p>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu>
  )
}
