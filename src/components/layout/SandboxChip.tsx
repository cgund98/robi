import styles from './SandboxChip.module.css'

const LABELS: Record<string, string> = {
  os: 'OS',
  container: 'Container',
  microvm: 'MicroVM'
}

/**
 * The sandbox the open chat runs in.
 *
 * Read-only: the value is stored once, when the chat first runs a sandboxed
 * command or when it was created with an override. Changing it would mean a
 * different VM disk or container, so the tooltip points at a new chat instead.
 */
export function SandboxChip(props: { mechanism: string | null; source: string }) {
  const label = () => {
    const mechanism = props.mechanism
    return mechanism ? (LABELS[mechanism] ?? mechanism) : 'Default'
  }
  const origin = () => {
    if (props.source === 'override') {
      return 'chosen when this chat was created'
    }
    if (props.mechanism) {
      return 'from the settings or sandbox.toml when this chat first ran a command'
    }
    return 'the first sandboxed command decides, from the settings and sandbox.toml'
  }
  return (
    <span
      class={styles.chip}
      title={`Sandbox: ${label()} — ${origin()}. It does not change; start a new chat for a different sandbox.`}
      data-testid="sandbox-chip"
    >
      {label()}
    </span>
  )
}
