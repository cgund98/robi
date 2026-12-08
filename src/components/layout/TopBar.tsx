import { OverflowMenu } from './OverflowMenu'
import styles from './TopBar.module.css'

export type TopBarProps = {
  /** The open session's title, or `Loading…` while the first read is in flight. */
  sessionTitle: string
  /** True while the session column is hidden. The bar then spans the window. */
  collapsed?: boolean
}

/**
 * The window bar over the chat shell: the session title and the overflow.
 *
 * The switch, back and forward live in `SidebarStrip`, in the strip above this
 * bar. The bar keeps its leading column empty so the title stays centred.
 */
export function TopBar(props: TopBarProps) {
  return (
    <header
      class={props.collapsed ? `${styles.bar} ${styles.barCollapsed}` : styles.bar}
      data-tauri-drag-region="deep"
    >
      <div class={styles.leading} />
      <div class={styles.center}>
        <span class={styles.title} title={props.sessionTitle}>
          {props.sessionTitle}
        </span>
      </div>
      <div class={styles.actions}>
        <OverflowMenu />
      </div>
    </header>
  )
}
