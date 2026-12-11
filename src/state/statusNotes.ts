import { mountStore, type StoreSet } from './storeDeps'

/** A passing status line, such as the result of a sync. Not an error. */
export type StatusNote = {
  id: string
  message: string
}

export type StatusNotesState = {
  notes: StatusNote[]
  /** Show `message` for `ms` milliseconds, then drop it. */
  show: (message: string, ms?: number) => void
  dismiss: (id: string) => void
}

/** How long a status note stays up. */
export const STATUS_NOTE_MS = 4000

let nextId = 0

export function createStatusNotes(set: StoreSet<StatusNotesState>): StatusNotesState {
  const dismiss = (id: string) =>
    set((state) => ({ notes: state.notes.filter((note) => note.id !== id) }))
  return {
    notes: [],
    show: (message, ms = STATUS_NOTE_MS) => {
      const note = { id: `status-${++nextId}`, message }
      set((state) => ({ notes: [...state.notes, note] }))
      setTimeout(() => dismiss(note.id), ms)
    },
    dismiss
  }
}

const host = mountStore<StatusNotesState>((set) => createStatusNotes(set))

export const statusNotes = host.state

/**
 * The passing note for a sync or base change that finished: "Synced onto
 * origin/main" or "Already up to date with origin/main". Nothing for a
 * conflict, which shows as the merge card.
 */
export function announceSync(status: {
  status?: string
  target?: string | null
  already?: boolean | null
}) {
  if (status.status !== 'synced') {
    return
  }
  const onto = status.target ?? 'the base'
  statusNotes.show(status.already ? `Already up to date with ${onto}` : `Synced onto ${onto}`)
}
