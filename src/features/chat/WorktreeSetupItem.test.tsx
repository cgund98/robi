import { render } from 'solid-js/web'
import { afterEach, describe, expect, it } from 'vitest'

import type { Worktree } from '../../api/sessions'
import { WorktreeSetupItem } from './WorktreeSetupItem'
import { noteWorktreeStep } from './worktreeSteps'

function preparing(phase: string): Worktree {
  return {
    path: '/work/app/.robi/worktrees/0193ab12',
    branch: 'robi/0193ab12',
    base: '0'.repeat(40),
    base_ref: 'HEAD',
    branch_source: 'generated',
    merge_sync: false,
    state: 'preparing',
    setup_phase: phase,
    message: null,
    phase_started_at: null
  }
}

const mounted: (() => void)[] = []

function mount(view: () => unknown) {
  const container = document.createElement('ul')
  document.body.appendChild(container)
  mounted.push(render(view as never, container))
  return container
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
})

describe('WorktreeSetupItem', () => {
  it('names the phase and the command running now', () => {
    noteWorktreeStep('s-item', {
      phase: 'sandbox',
      command: 'pnpm install',
      index: 1,
      total: 2,
      started_at: new Date().toISOString()
    })
    const container = mount(() => (
      <WorktreeSetupItem sessionId="s-item" worktree={preparing('sandbox')} />
    ))
    const text = container.textContent ?? ''
    expect(text).toContain('Running worktree setup · sandbox setup')
    expect(text).toContain('$pnpm install(1/2)')
  })

  it('says a tree is being made again', () => {
    const container = mount(() => (
      <WorktreeSetupItem
        sessionId="s-again"
        worktree={{ ...preparing('create'), message: 'recreating the worktree' }}
      />
    ))
    expect(container.textContent ?? '').toContain('Recreating worktree ·')
  })

  it('leaves out a command from the phase before', () => {
    noteWorktreeStep('s-old', {
      phase: 'host',
      command: 'cp .env.example .env',
      index: 1,
      total: 1,
      started_at: new Date().toISOString()
    })
    const container = mount(() => (
      <WorktreeSetupItem sessionId="s-old" worktree={preparing('sandbox')} />
    ))
    expect(container.textContent).not.toContain('cp .env.example')
  })
})
