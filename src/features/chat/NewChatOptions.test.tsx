import { render } from 'solid-js/web'
import { afterEach, describe, expect, it } from 'vitest'

import { NewChatOptions, type NewChatWorktree } from './NewChatOptions'

let dispose: (() => void) | undefined

afterEach(() => {
  dispose?.()
  dispose = undefined
  document.body.textContent = ''
})

function mount(worktree?: Partial<NewChatWorktree>) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  dispose = render(
    () => (
      <NewChatOptions
        sandbox={{ workspaceId: null, value: 'default', onSelect: () => {} }}
        worktree={
          worktree
            ? {
                on: false,
                onToggle: () => {},
                branch: '',
                onBranchInput: () => {},
                ...worktree
              }
            : undefined
        }
      />
    ),
    container
  )
  return container
}

function openWorktreeMenu(container: HTMLElement): HTMLElement {
  container.querySelector<HTMLButtonElement>('[data-testid="worktree-menu-trigger"]')!.click()
  return document.querySelector<HTMLElement>('[data-testid="worktree-menu"]')!
}

describe('the new-chat options', () => {
  it('shows the sandbox menu and a worktree menu that names its state', () => {
    const container = mount({ on: false })
    expect(container.querySelector('[aria-label="Sandbox"]')).not.toBeNull()
    const trigger = container.querySelector('[data-testid="worktree-menu-trigger"]')!
    expect(trigger.textContent).toContain('Worktree · Off')
  })

  it('names the typed branch on the trigger while the worktree is on', () => {
    const container = mount({ on: true, branch: 'ENG-123' })
    expect(container.querySelector('[data-testid="worktree-menu-trigger"]')!.textContent).toContain(
      'Worktree · ENG-123'
    )
  })

  it('shows only the sandbox menu when the workspace has no worktrees', () => {
    const container = mount(undefined)
    expect(container.querySelector('[aria-label="Sandbox"]')).not.toBeNull()
    expect(container.querySelector('[data-testid="worktree-menu-trigger"]')).toBeNull()
  })

  it('holds the switch and a labelled branch name in the dropdown', () => {
    const flips: boolean[] = []
    const typed: string[] = []
    const container = mount({
      on: true,
      onToggle: (on) => flips.push(on),
      onBranchInput: (name) => typed.push(name)
    })
    const menu = openWorktreeMenu(container)
    const toggle = menu.querySelector<HTMLButtonElement>('[data-testid="worktree-toggle"]')!
    expect(toggle.getAttribute('role')).toBe('switch')
    expect(toggle.getAttribute('aria-checked')).toBe('true')
    toggle.click()
    expect(flips).toEqual([false])

    const input = menu.querySelector<HTMLInputElement>('[data-testid="worktree-branch"]')!
    // The visible label names the field, for sight and for screen readers.
    const label = menu.querySelector<HTMLLabelElement>(`label[for="${input.id}"]`)!
    expect(label.textContent).toContain('Branch name')
    expect(input.placeholder).toBe('Generated if empty')
    expect(input.disabled).toBe(false)
    input.value = 'ENG-123'
    input.dispatchEvent(new InputEvent('input', { bubbles: true }))
    expect(typed).toEqual(['ENG-123'])
  })

  it('disables the branch name while the worktree is off', () => {
    const container = mount({ on: false })
    const menu = openWorktreeMenu(container)
    const input = menu.querySelector<HTMLInputElement>('[data-testid="worktree-branch"]')!
    expect(input.disabled).toBe(true)
    expect(menu.textContent).toContain('Turn the worktree on to name its branch')
  })

  it('is locked on while the chosen sandbox needs it', () => {
    const flips: boolean[] = []
    const container = mount({
      on: true,
      onToggle: (on) => flips.push(on),
      locked: true,
      lockedReason: 'MicroVM needs its own worktree, so this chat keeps one'
    })
    const menu = openWorktreeMenu(container)
    const toggle = menu.querySelector<HTMLButtonElement>('[data-testid="worktree-toggle"]')!
    expect(toggle.getAttribute('aria-disabled')).toBe('true')
    expect(toggle.getAttribute('data-locked')).toBe('true')
    expect(toggle.disabled).toBe(true)
    expect(menu.textContent).toContain('MicroVM needs its own worktree, so this chat keeps one')
    toggle.click()
    expect(flips).toEqual([])
    // Locked on still takes a branch name.
    expect(menu.querySelector<HTMLInputElement>('[data-testid="worktree-branch"]')!.disabled).toBe(
      false
    )
  })
})
