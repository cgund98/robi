import { MemoryRouter, Route, createMemoryHistory } from '@solidjs/router'
import { render } from 'solid-js/web'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import { SidebarToggle } from './SidebarToggle'
import { patchSidebar, readStoredCollapsed, sidebar } from '../../state/sidebarStore'

beforeEach(() => {
  localStorage.clear()
  patchSidebar({ collapsed: false })
})

afterEach(() => {
  localStorage.clear()
  patchSidebar({ collapsed: false })
})

function mount() {
  const history = createMemoryHistory()
  history.set({ value: '/sessions/s1', replace: true, scroll: false })
  const container = document.createElement('div')
  document.body.appendChild(container)
  const dispose = render(
    () => (
      <MemoryRouter history={history} root={(root) => root.children}>
        <Route path="/*" component={() => <SidebarToggle />} />
      </MemoryRouter>
    ),
    container
  )
  return { container, dispose }
}

function button(container: HTMLElement): HTMLButtonElement {
  return container.querySelector('button') as HTMLButtonElement
}

describe('SidebarToggle', () => {
  it('names the action and reports the column state', () => {
    const { container, dispose } = mount()
    expect(button(container).getAttribute('aria-label')).toBe('Hide sidebar')
    expect(button(container).getAttribute('aria-pressed')).toBe('true')
    expect(button(container).getAttribute('aria-controls')).toBe('session-sidebar')
    dispose()
  })

  it('collapses the column and flips its label and pressed state', async () => {
    const { container, dispose } = mount()
    button(container).click()
    await Promise.resolve()
    expect(sidebar.collapsed).toBe(true)
    expect(button(container).getAttribute('aria-label')).toBe('Show sidebar')
    expect(button(container).getAttribute('aria-pressed')).toBe('false')
    dispose()
  })

  it('remembers the choice', () => {
    const { container, dispose } = mount()
    button(container).click()
    expect(readStoredCollapsed()).toBe(true)
    expect(localStorage.getItem('robi.sidebarCollapsed')).toBe('1')
    dispose()
  })

  it('opens again from the collapsed state', async () => {
    const { container, dispose } = mount()
    button(container).click()
    button(container).click()
    await Promise.resolve()
    expect(sidebar.collapsed).toBe(false)
    expect(readStoredCollapsed()).toBe(false)
    dispose()
  })
})
