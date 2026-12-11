import { Dialog } from '@kobalte/core/dialog'
import { createResource, createSignal, Show } from 'solid-js'

import { getWorktree, type Worktree } from '../../api/sessions'
import { Check, Clipboard, XMark } from '../../components/ui/icons'
import { sandboxLabel, sandboxOrigin } from '../sandbox/labels'
import { GONE_HINT, HOLDS_A_TREE, SHOWN, STATE_LABEL } from './worktreeState'
import styles from './EnvironmentPanel.module.css'

export type EnvironmentPanelProps = {
  sessionId: string
  /** The session's worktree, or null or `root` for one in the workspace root. */
  worktree: Worktree | null | undefined
  /** The session's sandbox, or null while it has none stored. */
  sandbox: { mechanism: string | null; source: string } | null | undefined
  onClose: () => void
}

function plural(count: number, one: string, many: string): string {
  return `${count} ${count === 1 ? one : many}`
}

/**
 * The session's environment in full, in a sheet from the right edge: the
 * sandbox, then the worktree's branch, path, base, change counts, and setup
 * log, each one copyable. A session in the workspace root shows the sandbox
 * and says it has no worktree. The worktree chip's "More details" and the
 * sandbox chip open it. Mounted while it is open, so each open reads the counts
 * fresh.
 */
export function EnvironmentPanel(props: EnvironmentPanelProps) {
  const [copied, setCopied] = createSignal<string | null>(null)
  const tree = () => (props.worktree && SHOWN.has(props.worktree.state) ? props.worktree : null)
  const holdsTree = () => Boolean(props.worktree && HOLDS_A_TREE.has(props.worktree.state))
  const [detail] = createResource(
    () => (holdsTree() ? props.sessionId : null),
    (id) => getWorktree(id)
  )
  const sandbox = () => props.sandbox ?? { mechanism: null, source: 'default' }
  const origin = () => {
    const clause = sandboxOrigin(sandbox().mechanism, sandbox().source)
    return `${clause[0].toUpperCase()}${clause.slice(1)}.`
  }

  const copy = (key: string, text: string) => {
    void navigator.clipboard.writeText(text).then(() => {
      setCopied(key)
      setTimeout(() => setCopied((current) => (current === key ? null : current)), 1500)
    })
  }

  return (
    <Dialog open onOpenChange={(open) => !open && props.onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay class={styles.overlay} />
        <Dialog.Content class={styles.sheet} data-testid="environment-panel">
          <header class={styles.header}>
            <Dialog.Title class={styles.title}>Environment</Dialog.Title>
            <Show when={tree()}>
              {(worktree) => <span class={styles.state}>{STATE_LABEL[worktree().state]}</span>}
            </Show>
            <Dialog.CloseButton class={styles.close} aria-label="Close">
              <XMark size={14} aria-hidden="true" />
            </Dialog.CloseButton>
          </header>
          <dl class={styles.facts}>
            <Fact
              label="Sandbox"
              value={sandboxLabel(sandbox().mechanism)}
              note={origin()}
              testId="environment-sandbox"
            />
            <Show
              when={tree()}
              fallback={
                <Fact
                  label="Worktree"
                  value="None"
                  note={props.worktree?.message ?? 'This chat works in the workspace root.'}
                />
              }
            >
              {(worktree) => (
                <>
                  <Fact
                    label="Branch"
                    value={worktree().branch}
                    copied={copied() === 'branch'}
                    onCopy={() => copy('branch', worktree().branch)}
                  />
                  <Show when={holdsTree()}>
                    <Fact
                      label="Path"
                      value={worktree().path}
                      copied={copied() === 'path'}
                      onCopy={() => copy('path', worktree().path)}
                    />
                  </Show>
                  <Fact
                    label="Base"
                    value={`${worktree().base_ref} @ ${worktree().base.slice(0, 8)}`}
                    copied={copied() === 'base'}
                    onCopy={() => copy('base', worktree().base)}
                    copyLabel="Copy base commit"
                  />
                  <Show when={detail()}>
                    {(info) => (
                      <Fact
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
                      <Fact
                        label="Setup log"
                        value={log()}
                        copied={copied() === 'log'}
                        onCopy={() => copy('log', log())}
                      />
                    )}
                  </Show>
                </>
              )}
            </Show>
          </dl>
          <Show when={tree() && (tree()!.message ?? (holdsTree() ? null : GONE_HINT))}>
            {(message) => <p class={styles.message}>{message()}</p>}
          </Show>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}

/** One labelled fact; with `onCopy`, a clipboard button beside the value. */
function Fact(props: {
  label: string
  value: string
  /** A muted line under the value. */
  note?: string
  onCopy?: () => void
  copied?: boolean
  copyLabel?: string
  testId?: string
}) {
  const copyLabel = () => props.copyLabel ?? `Copy ${props.label.toLowerCase()}`
  return (
    <div class={styles.fact} data-testid={props.testId}>
      <dt class={styles.label}>{props.label}</dt>
      <dd class={styles.value}>
        <span title={props.value}>{props.value}</span>
        <Show when={props.onCopy}>
          {(onCopy) => (
            <button
              type="button"
              class={styles.copy}
              aria-label={copyLabel()}
              title={props.copied ? 'Copied' : copyLabel()}
              onClick={() => onCopy()()}
            >
              <Show when={props.copied} fallback={<Clipboard size={13} aria-hidden="true" />}>
                <Check size={13} aria-hidden="true" />
              </Show>
            </button>
          )}
        </Show>
      </dd>
      <Show when={props.note}>{(note) => <dd class={styles.note}>{note()}</dd>}</Show>
    </div>
  )
}
