import { HistoryNav } from './HistoryNav'
import { SidebarToggle } from './SidebarToggle'
import styles from './SidebarStrip.module.css'

/**
 * The chat shell's one window-strip row: the sidebar switch, then back and
 * forward.
 *
 * It sits over the column while the column is open and over the canvas once it
 * is closed, in the same place either way, so the controls do not move under the
 * pointer that just clicked one. History lives here rather than in the bar so it
 * survives collapsing the column, which unmounts the sidebar.
 */
export function SidebarStrip() {
  return (
    <div class={styles.strip}>
      <SidebarToggle />
      <HistoryNav />
    </div>
  )
}
