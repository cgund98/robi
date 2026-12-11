import type { Worktree } from '../../api/sessions'
import { openPath, reporting } from '../../features/editor/open'
import { editors, openLabel } from '../../state/editorStore'
import { CodeBracket } from '../ui/icons'
import { createSignal, onMount, Show } from 'solid-js'
import { EnvironmentPanel } from '../../features/worktrees/EnvironmentPanel'
import { OverflowMenu } from './OverflowMenu'
import styles from './TopBar.module.css'
import { SandboxChip } from './SandboxChip'
import { WorktreeChip } from './WorktreeChip'
import { PullRequestChip } from './PullRequestChip'

export type TopBarProps = {
  /** The open session's title, or `Loading…` while the first read is in flight. */
  sessionTitle: string
  /** True while the session column is hidden. The bar then spans the window. */
  collapsed?: boolean
  /** The open session's worktree. The bar names its branch while it has one. */
  worktree?: Worktree | null
  /** The open session, for the environment menu's detail read. */
  sessionId?: string | null
  /** The sandbox the open session runs in, or null while it has no value yet. */
  sandbox?: { mechanism: string | null; source: string } | null
  /** Called after a branch action, so the session row is read again. */
  onWorktreeChanged?: (sessionId: string) => void
}

/**
 * The window bar over the chat shell: the session title, the session's branch
 * when it works in a worktree, and the overflow.
 *
 * The switch, back and forward live in `SidebarStrip`, in the strip above this
 * bar. The title sits at the bar's left; the branch and the overflow at its right.
 */
export function TopBar(props: TopBarProps) {
  onMount(() => editors.ensure())
  // A worktree session opens its tree from the chip's menu. One in the
  // workspace root has no chip menu, so the bar carries the action.
  const inRoot = () => !props.worktree || props.worktree.state === 'root'
  // The environment panel, opened from the worktree chip's "More details" or
  // the sandbox chip. Held here so both chips open the same one.
  const [details, setDetails] = createSignal(false)
  return (
    <header
      class={props.collapsed ? `${styles.bar} ${styles.barCollapsed}` : styles.bar}
      data-tauri-drag-region="deep"
    >
      <div class={styles.center}>
        <span class={styles.title} title={props.sessionTitle}>
          {props.sessionTitle}
        </span>
      </div>
      <div class={styles.actions}>
        <WorktreeChip
          sessionId={props.sessionId ?? null}
          worktree={props.worktree}
          onDetails={() => setDetails(true)}
          onChanged={props.onWorktreeChanged}
        />
        <PullRequestChip
          sessionId={props.sessionId ?? null}
          worktree={props.worktree}
          onChanged={props.onWorktreeChanged}
        />
        <Show when={props.sandbox ? props.sandbox : null}>
          {(sandbox) => (
            <SandboxChip
              mechanism={sandbox().mechanism ?? null}
              source={sandbox().source}
              onOpen={props.sessionId ? () => setDetails(true) : undefined}
            />
          )}
        </Show>
        <Show when={props.sessionId && inRoot() ? props.sessionId : null}>
          {(id) => (
            <button
              type="button"
              class={styles.iconButton}
              title={openLabel()}
              aria-label={openLabel()}
              data-testid="open-in-editor"
              onClick={() => reporting(() => openPath({ sessionId: id() }), id())}
            >
              <CodeBracket size={15} aria-hidden="true" />
            </button>
          )}
        </Show>
        <OverflowMenu />
      </div>
      <Show when={details() && props.sessionId ? props.sessionId : null}>
        {(id) => (
          <EnvironmentPanel
            sessionId={id()}
            worktree={props.worktree}
            sandbox={props.sandbox}
            onClose={() => setDetails(false)}
          />
        )}
      </Show>
    </header>
  )
}
