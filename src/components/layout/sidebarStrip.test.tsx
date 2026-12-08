import { MemoryRouter, Route, createMemoryHistory } from '@solidjs/router'
import { render } from 'solid-js/web'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'

import { SidebarStrip } from './SidebarStrip'
import { patchSidebar } from '../../state/sidebarStore'

beforeEach(() => {
  localStorage.clear()
  patchSidebar({ collapsed: true })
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
        <Route path="/*" component={() => <SidebarStrip />} />
      </MemoryRouter>
    ),
    container
  )
  return { container, dispose }
}

describe('SidebarStrip', () => {
  it('puts the switch and the history pair in one row', () => {
    const { container, dispose } = mount()
    const strip = container.querySelector('div')
    const labels = [...(strip?.querySelectorAll('button') ?? [])].map((button) =>
      button.getAttribute('aria-label')
    )
    expect(labels).toEqual(['Show sidebar', 'Back', 'Forward'])
    dispose()
  })

  it('keeps history usable while the column is open', async () => {
    patchSidebar({ collapsed: false })
    const { container, dispose } = mount()
    const labels = [...container.querySelectorAll('button')].map((button) =>
      button.getAttribute('aria-label')
    )
    expect(labels).toContain('Hide sidebar')
    expect(labels).toContain('Back')
    expect(labels).toContain('Forward')
    dispose()
  })
})
