import { describe, expect, it } from 'vitest'

import { elapsed, noteWorktreeStep, phaseLabel, worktreeStep } from './worktreeSteps'

describe('worktree steps', () => {
  it('records a progress frame and ignores a malformed one', () => {
    noteWorktreeStep('s1', {
      phase: 'sandbox',
      command: 'pnpm install',
      index: 1,
      total: 2,
      started_at: '2026-12-08T10:00:00.000Z'
    })
    noteWorktreeStep('s1', { phase: 'host' })
    expect(worktreeStep('s1')).toEqual({
      phase: 'sandbox',
      command: 'pnpm install',
      index: 1,
      total: 2,
      startedAt: '2026-12-08T10:00:00.000Z'
    })
  })

  it('names each phase', () => {
    expect(phaseLabel('create')).toBe('creating worktree')
    expect(phaseLabel('host')).toBe('host setup')
    expect(phaseLabel('sandbox')).toBe('sandbox setup')
    expect(phaseLabel(null)).toBe('preparing')
  })

  it('counts minutes, then hours', () => {
    const start = '2026-12-08T10:00:00.000Z'
    const base = Date.parse(start)
    expect(elapsed(start, base + 42_000)).toBe('0:42')
    expect(elapsed(start, base + 3_725_000)).toBe('1:02:05')
  })
})
