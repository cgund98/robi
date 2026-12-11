import { listWorktrees, type MergeStatus, type WorktreeList } from '../api/worktrees'
import { mountStore, type StoreGet, type StoreSet } from './storeDeps'

/** How long a burst of session frames waits before the list is read again. */
const RELOAD_DELAY_MS = 400

export type WorktreeState = {
  /** The list for `workspaceId`. Null until the first read lands or after a failed one. */
  list: WorktreeList | null
  workspaceId: string | null
  loading: boolean
  error: string | null
  /** The worktrees dialog is open. */
  listOpen: boolean
  /** The session the merge dialog is open for. */
  mergeSessionId: string | null
  /** The session the conflict panel is open for. */
  conflictSessionId: string | null
  /**
   * The last stopped merge read per session, while its row has a
   * `merge_target`: the branch chip marks a conflict from it.
   */
  merges: Record<string, MergeStatus>
  /**
   * Bumped per session on each `robi.session.v1.updated` frame, so a card or a
   * dialog showing that session's merge can read it again.
   */
  ticks: Record<string, number>
  /**
   * A merge the card finished, per session. The row's `merge_target` clears
   * when it lands, so the card keeps the result here until dismissed.
   */
  landed: Record<string, MergeStatus>
  load: (workspaceId: string | null) => Promise<void>
  /** Read the list again after a short pause, folding a burst into one read. */
  scheduleReload: () => void
  noteSessionUpdate: (sessionId: string) => void
  openList: () => void
  closeList: () => void
  openMerge: (sessionId: string) => void
  closeMerge: () => void
  openConflicts: (sessionId: string) => void
  closeConflicts: () => void
  /**
   * Keep the merge's latest status for the chip, and open the conflict panel
   * when a merge, sync, or base change just stopped on one. `open: false`
   * records without opening, as a read of a merge already stopped does.
   * Null forgets it.
   */
  noteMergeStatus: (sessionId: string, status: MergeStatus | null, open?: boolean) => void
  noteLanded: (sessionId: string, status: MergeStatus | null) => void
}

export function createWorktreeState(
  set: StoreSet<WorktreeState>,
  get: StoreGet<WorktreeState>
): WorktreeState {
  let generation = 0
  let timer: ReturnType<typeof setTimeout> | null = null

  const load = async (workspaceId: string | null): Promise<void> => {
    generation += 1
    const mine = generation
    if (!workspaceId) {
      set({ list: null, workspaceId: null, loading: false, error: null })
      return
    }
    const switched = get().workspaceId !== workspaceId
    set({
      workspaceId,
      loading: true,
      ...(switched ? { list: null, error: null } : {})
    })
    try {
      const list = await listWorktrees(workspaceId)
      if (mine === generation) {
        set({ list, loading: false, error: null })
      }
    } catch (err) {
      if (mine === generation) {
        set({
          loading: false,
          error: err instanceof Error ? err.message : 'Failed to list worktrees'
        })
      }
    }
  }

  return {
    list: null,
    workspaceId: null,
    loading: false,
    error: null,
    listOpen: false,
    mergeSessionId: null,
    conflictSessionId: null,
    merges: {},
    ticks: {},
    landed: {},
    load,
    scheduleReload: () => {
      if (timer !== null) {
        clearTimeout(timer)
      }
      timer = setTimeout(() => {
        timer = null
        void load(get().workspaceId)
      }, RELOAD_DELAY_MS)
    },
    noteSessionUpdate: (sessionId) => {
      set((state) => ({
        ticks: { ...state.ticks, [sessionId]: (state.ticks[sessionId] ?? 0) + 1 }
      }))
      // A closed dialog leaves the list to the row-state watcher: reading it
      // runs git per tree, and most frames are turn progress.
      if (get().listOpen) {
        get().scheduleReload()
      }
    },
    openList: () => {
      set({ listOpen: true })
      void load(get().workspaceId)
    },
    closeList: () => set({ listOpen: false }),
    openMerge: (sessionId) => set({ mergeSessionId: sessionId }),
    closeMerge: () => set({ mergeSessionId: null }),
    openConflicts: (sessionId) => set({ conflictSessionId: sessionId }),
    closeConflicts: () => set({ conflictSessionId: null }),
    noteMergeStatus: (sessionId, status, open = true) => {
      set((state) => {
        const merges = { ...state.merges }
        if (
          status &&
          status.status !== 'idle' &&
          status.status !== 'merged' &&
          status.status !== 'synced'
        ) {
          merges[sessionId] = status
        } else {
          delete merges[sessionId]
        }
        const opens = open && status?.status === 'conflicted'
        const closes = status?.status !== 'conflicted' && state.conflictSessionId === sessionId
        return {
          merges,
          ...(opens ? { conflictSessionId: sessionId } : {}),
          ...(closes ? { conflictSessionId: null } : {})
        }
      })
    },
    noteLanded: (sessionId, status) => {
      set((state) => {
        const next = { ...state.landed }
        if (status) {
          next[sessionId] = status
        } else {
          delete next[sessionId]
        }
        return { landed: next }
      })
    }
  }
}

const worktreeHost = mountStore<WorktreeState>((set, get) => createWorktreeState(set, get))

export const worktrees = worktreeHost.state

export function patchWorktrees(partial: Partial<WorktreeState>): void {
  worktreeHost.set(partial)
}

/** The cap refusal names this setting; the error then offers **Manage worktrees**. */
export function isWorktreeCapError(message: string | null | undefined): boolean {
  return Boolean(message && message.includes('worktree_max_per_workspace'))
}
