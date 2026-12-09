import type { Worktree } from '../../api/sessions'
import { OverflowMenu } from './OverflowMenu'
import styles from './TopBar.module.css'
import { WorktreeChip } from './WorktreeChip'

export type TopBarProps = {
  /** The open session's title, or `Loading…` while the first read is in flight. */
  sessionTitle: string
  /** True while the session column is hidden. The bar then spans the window. */
  collapsed?: boolean
  /** The open session's worktree. The bar names its branch while it has one. */
  worktree?: Worktree | null
  /** The open session, for the environment menu's detail read. */
  sessionId?: string | null
}

/**
 * The window bar over the chat shell: the session title, the session's branch
 * when it works in a worktree, and the overflow.
 *
 * The switch, back and forward live in `SidebarStrip`, in the strip above this
 * bar. The title sits at the bar's left; the branch and the overflow at its right.
 */
export function TopBar(props: TopBarProps) {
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
        <WorktreeChip sessionId={props.sessionId ?? null} worktree={props.worktree} />
        <OverflowMenu />
      </div>
    </header>
  )
}
