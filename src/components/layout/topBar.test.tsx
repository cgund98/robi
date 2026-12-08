import { MemoryRouter, Route, createMemoryHistory } from '@solidjs/router'
import { render } from 'solid-js/web'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { TopBar } from './TopBar'

beforeEach(() => {
  // The bar's overflow polls the API's health. Answer it so the test does no
  // network work and no mark appears.
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.resolve(new Response('Ok', { status: 200 })))
  )
})

afterEach(() => {
  vi.unstubAllGlobals()
})

function mount(title = 'Fix the parser') {
  const history = createMemoryHistory()
  history.set({ value: '/sessions/s1', replace: true, scroll: false })
  const container = document.createElement('div')
  document.body.appendChild(container)
  const dispose = render(
    () => (
      <MemoryRouter history={history} root={(props) => props.children}>
        <Route path="/*" component={() => <TopBar sessionTitle={title} />} />
      </MemoryRouter>
    ),
    container
  )
  return { container, dispose }
}

describe('TopBar', () => {
  it('carries no navigation of its own', () => {
    const { container, dispose } = mount()
    const labels = [...container.querySelectorAll('header button')].map((button) =>
      button.getAttribute('aria-label')
    )
    expect(labels).not.toContain('Back')
    expect(labels).not.toContain('Forward')
    expect(labels).not.toContain('New chat')
    expect(labels).not.toContain('Settings')
    expect(labels?.some((label) => label?.startsWith('Workspace'))).toBe(false)
    dispose()
  })

  it('shows the session title as text, not a menu trigger', () => {
    const { container, dispose } = mount()
    expect(container.textContent).toContain('Fix the parser')
    expect(container.querySelector('[aria-label$="recents"]')).toBeNull()
    dispose()
  })

  it('has no review entry point', () => {
    const { container, dispose } = mount()
    expect(container.textContent).not.toContain('Review')
    dispose()
  })
})
