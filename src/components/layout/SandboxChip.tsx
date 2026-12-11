import { sandboxLabel, sandboxOrigin } from '../../features/sandbox/labels'
import styles from './SandboxChip.module.css'

/**
 * The sandbox the open chat runs in. A click opens the environment panel.
 *
 * The value is stored once, when the chat first runs a sandboxed command or
 * when it was created with an override. Changing it would mean a different VM
 * disk or container, so the tooltip points at a new chat instead.
 */
export function SandboxChip(props: {
  mechanism: string | null
  source: string
  onOpen?: () => void
}) {
  const label = () => sandboxLabel(props.mechanism)
  return (
    <button
      type="button"
      class={styles.chip}
      title={`Sandbox: ${label()} — ${sandboxOrigin(props.mechanism, props.source)}. It does not change; start a new chat for a different sandbox.`}
      aria-label={`Sandbox: ${label()}. Open the environment panel`}
      onClick={() => props.onOpen?.()}
      data-testid="sandbox-chip"
    >
      {label()}
    </button>
  )
}
