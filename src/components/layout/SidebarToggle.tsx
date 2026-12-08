import { PanelLeft } from '../ui/icons'
import styles from './SidebarToggle.module.css'
import { sidebar } from '../../state/sidebarStore'

/**
 * The sidebar's collapse switch. `SidebarStrip` places it in the window strip
 * beside the macOS window buttons.
 */
export function SidebarToggle() {
  const label = () => (sidebar.collapsed ? 'Show sidebar' : 'Hide sidebar')

  return (
    <button
      type="button"
      class={styles.toggle}
      aria-label={label()}
      title={label()}
      aria-pressed={!sidebar.collapsed}
      aria-controls="session-sidebar"
      onClick={() => sidebar.toggle()}
    >
      <PanelLeft size={16} />
    </button>
  )
}
