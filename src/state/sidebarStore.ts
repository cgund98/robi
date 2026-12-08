import { mountStore, type StoreSet } from './storeDeps'

const STORAGE_KEY = 'robi.sidebarCollapsed'

export type SidebarState = {
  /** True while the session column is hidden. */
  collapsed: boolean
  toggle: () => void
}

export function readStoredCollapsed(): boolean {
  try {
    return localStorage.getItem(STORAGE_KEY) === '1'
  } catch {
    // A blocked storage backend costs the remembered choice, not the toggle.
    return false
  }
}

export function writeStoredCollapsed(collapsed: boolean): void {
  try {
    localStorage.setItem(STORAGE_KEY, collapsed ? '1' : '0')
  } catch {
    // Same: the window still collapses for this page load.
  }
}

export function createSidebarState(
  set: StoreSet<SidebarState>,
  get: () => SidebarState
): SidebarState {
  return {
    collapsed: readStoredCollapsed(),
    toggle: () => {
      const next = !get().collapsed
      writeStoredCollapsed(next)
      set({ collapsed: next })
    }
  }
}

const sidebarHost = mountStore<SidebarState>((set, get) => createSidebarState(set, get))

export const sidebar = sidebarHost.state

export function patchSidebar(partial: Partial<SidebarState>): void {
  sidebarHost.set(partial)
}
