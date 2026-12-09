import { listEditors, type EditorEntry, type EditorList } from '../api/editors'
import { mountStore, type StoreGet, type StoreSet } from './storeDeps'

export type EditorState = {
  /** What the API found. Null until the first read lands. */
  list: EditorList | null
  loading: boolean
  error: string | null
  /** Read the list. `refresh` asks the API to look for editors again. */
  load: (refresh?: boolean) => Promise<void>
  /** Load once; later calls reuse the list. */
  ensure: () => void
}

export function createEditorState(
  set: StoreSet<EditorState>,
  get: StoreGet<EditorState>
): EditorState {
  let generation = 0
  const load = async (refresh = false): Promise<void> => {
    generation += 1
    const mine = generation
    set({ loading: true })
    try {
      const list = await listEditors(refresh)
      if (mine === generation) {
        set({ list, loading: false, error: null })
      }
    } catch (err) {
      if (mine === generation) {
        set({
          loading: false,
          error: err instanceof Error ? err.message : 'Failed to list editors'
        })
      }
    }
  }
  return {
    list: null,
    loading: false,
    error: null,
    load,
    ensure: () => {
      if (!get().list && !get().loading) {
        void load()
      }
    }
  }
}

const editorHost = mountStore<EditorState>((set, get) => createEditorState(set, get))

export const editors = editorHost.state

/** What a click opens with. Null until the list loads. */
export function resolvedEditor(): EditorEntry | null {
  return editors.list?.resolved ?? null
}

/** The label of the main open action: "Open in Zed". */
export function openLabel(): string {
  const resolved = resolvedEditor()
  if (!resolved) {
    return 'Open in editor'
  }
  if (resolved.id === 'system') {
    return 'Open with system app'
  }
  if (resolved.id === 'custom') {
    return 'Open with command'
  }
  return `Open in ${resolved.name}`
}

/** Detected editors other than the resolved one, for an "Open in…" submenu. */
export function otherEditors(): EditorEntry[] {
  const list = editors.list
  if (!list) {
    return []
  }
  return list.detected.filter((entry) => entry.id !== list.resolved.id)
}
