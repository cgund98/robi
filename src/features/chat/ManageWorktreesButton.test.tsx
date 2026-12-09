import { render } from 'solid-js/web'
import { afterEach, describe, expect, it } from 'vitest'

import { patchWorktrees, worktrees } from '../../state/worktreeStore'
import { ManageWorktreesButton } from './ManageWorktreesButton'

const CAP_ERROR =
  'This workspace already has 8 worktrees (8 of 8 in use). Remove one, or raise worktree_max_per_workspace.'

const mounted: (() => void)[] = []

function mount(error: string | null) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(render(() => <ManageWorktreesButton error={error} />, container))
  return container
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  patchWorktrees({ listOpen: false })
})

describe('ManageWorktreesButton', () => {
  it('opens the worktrees list from the cap refusal', () => {
    const container = mount(CAP_ERROR)
    const button = container.querySelector<HTMLButtonElement>('[data-testid="manage-worktrees"]')!
    expect(button.textContent).toBe('Manage worktrees')
    button.click()
    expect(worktrees.listOpen).toBe(true)
  })

  it('stays out of other errors', () => {
    const container = mount('The model provider timed out')
    expect(container.querySelector('[data-testid="manage-worktrees"]')).toBeNull()
  })
})
