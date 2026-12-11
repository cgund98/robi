import { MemoryRouter, Route, createMemoryHistory } from '@solidjs/router'
import { render } from 'solid-js/web'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../api/changeRequests', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/changeRequests')>()),
  getChangeRequest: vi.fn().mockResolvedValue(null),
  refreshChangeRequest: vi.fn().mockResolvedValue(null)
}))

import { TopBar, type TopBarProps } from './TopBar'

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

function mount(title = 'Fix the parser', extra: Partial<TopBarProps> = {}) {
  const history = createMemoryHistory()
  history.set({ value: '/sessions/s1', replace: true, scroll: false })
  const container = document.createElement('div')
  document.body.appendChild(container)
  const dispose = render(
    () => (
      <MemoryRouter history={history} root={(props) => props.children}>
        <Route path="/*" component={() => <TopBar sessionTitle={title} {...extra} />} />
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

  it('opens the environment panel from the sandbox chip', async () => {
    const { container, dispose } = mount('Fix the parser', {
      sessionId: 's1',
      sandbox: { mechanism: 'container', source: 'override' },
      worktree: {
        path: '/work/app',
        branch: '',
        base: '',
        base_ref: '',
        branch_source: 'generated',
        merge_sync: false,
        state: 'root',
        setup_phase: null,
        message: null,
        phase_started_at: null
      }
    })
    container.querySelector<HTMLButtonElement>('[data-testid="sandbox-chip"]')!.click()
    await Promise.resolve()
    const panel = document.querySelector('[data-testid="environment-panel"]')!
    expect(panel).not.toBeNull()
    expect(panel.querySelector('[data-testid="environment-sandbox"]')!.textContent).toContain(
      'Container'
    )
    // A session in the workspace root: the sandbox, and no worktree.
    expect(panel.textContent).toContain('This chat works in the workspace root.')
    dispose()
    document.body.innerHTML = ''
  })
})
