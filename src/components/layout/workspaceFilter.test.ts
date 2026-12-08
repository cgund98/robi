import { describe, expect, it } from 'vitest'

import { filterWorkspaces } from './workspaceFilter'

const LIST = [
  { name: 'Robi', root: '/Users/me/robi' },
  { name: 'Synchroni', root: '/Users/me/synchroni' },
  { name: 'Robi docs', root: '/Users/me/robi-docs' }
]

describe('filterWorkspaces', () => {
  it('matches the name, case-insensitively', () => {
    expect(filterWorkspaces(LIST, 'SYNC').map((item) => item.name)).toEqual(['Synchroni'])
  })

  it('matches the root path', () => {
    expect(filterWorkspaces(LIST, 'robi-docs').map((item) => item.name)).toEqual(['Robi docs'])
  })

  it('returns every row for an empty query', () => {
    expect(filterWorkspaces(LIST, '   ')).toHaveLength(3)
  })

  it('returns nothing when no row matches', () => {
    expect(filterWorkspaces(LIST, 'zzz')).toEqual([])
  })
})
