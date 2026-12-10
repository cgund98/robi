import { describe, expect, it } from 'vitest'

import { cleanupText, clearCleanupStep, noteCleanupStep } from './cleanupSteps'

describe('cleanup steps', () => {
  it('names the step and where it sits', () => {
    noteCleanupStep('s1', { job: 'delete', step: 'remove_tree', index: 2, total: 5 })

    expect(cleanupText('s1', 'delete')).toBe('Deleting · removing the worktree (2/5)')
  })

  it('shows the teardown command', () => {
    noteCleanupStep('s2', {
      job: 'remove',
      step: 'teardown',
      command: 'pnpm db:drop',
      index: 2,
      total: 4
    })

    expect(cleanupText('s2', 'remove')).toBe('Removing worktree · running pnpm db:drop (2/4)')
  })

  it('does not show another job’s step, a cleared one, or a malformed frame', () => {
    noteCleanupStep('s3', { job: 'remove', step: 'snapshot', index: 1, total: 3 })
    expect(cleanupText('s3', 'delete')).toBe('Deleting…')

    clearCleanupStep('s3')
    expect(cleanupText('s3', 'remove')).toBe('Removing worktree…')

    noteCleanupStep('s3', { step: 'snapshot' })
    expect(cleanupText('s3', 'remove')).toBe('Removing worktree…')
  })
})
