import { afterEach, describe, expect, it, vi } from 'vitest'

import { announceSync, statusNotes } from './statusNotes'

afterEach(() => {
  vi.useRealTimers()
  statusNotes.notes.forEach((note) => statusNotes.dismiss(note.id))
})

describe('statusNotes', () => {
  it('shows a note, then drops it after the timer', () => {
    vi.useFakeTimers()
    statusNotes.show('Saved', 1000)
    expect(statusNotes.notes.map((note) => note.message)).toEqual(['Saved'])
    vi.advanceTimersByTime(999)
    expect(statusNotes.notes).toHaveLength(1)
    vi.advanceTimersByTime(1)
    expect(statusNotes.notes).toHaveLength(0)
  })

  it('announces a finished sync and nothing for a conflict', () => {
    vi.useFakeTimers()
    announceSync({ status: 'synced', target: 'origin/main', already: false })
    announceSync({ status: 'synced', target: 'main', already: true })
    announceSync({ status: 'conflicted', target: 'main' })
    expect(statusNotes.notes.map((note) => note.message)).toEqual([
      'Synced onto origin/main',
      'Already up to date with main'
    ])
  })
})
