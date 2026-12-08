import { MemoryRouter, Route, createMemoryHistory } from '@solidjs/router'
import { render } from 'solid-js/web'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { ChatSession } from '../../api/sessions'
import { SessionSearchDialog } from './SessionSearchDialog'

function session(overrides: Partial<ChatSession> & { id: string; title: string }): ChatSession {
  return {
    has_pending_agent: false,
    turn_display: 'idle',
    ...overrides
  } as ChatSession
}

const SESSIONS = [
  session({ id: 's1', title: 'Fix the parser' }),
  session({ id: 's2', title: 'Render the top bar' }),
  session({ id: 's3', title: 'Write the docs' })
]

beforeEach(() => {
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.resolve(new Response('Ok', { status: 200 })))
  )
})

afterEach(() => {
  vi.unstubAllGlobals()
})

function mount(props: Partial<Parameters<typeof SessionSearchDialog>[0]> = {}) {
  const history = createMemoryHistory()
  history.set({ value: '/sessions/s1', replace: true, scroll: false })
  const container = document.createElement('div')
  document.body.appendChild(container)
  const merged = {
    open: true,
    sessions: SESSIONS,
    activeSessionId: 's1',
    onSelectSession: () => {},
    onClose: () => {},
    ...props
  }
  const dispose = render(
    () => (
      <MemoryRouter history={history} root={(root) => root.children}>
        <Route path="/*" component={() => <SessionSearchDialog {...merged} />} />
      </MemoryRouter>
    ),
    container
  )
  return { container, dispose }
}

function dialog(): HTMLElement {
  return document.body.querySelector('[role="dialog"]') as HTMLElement
}

function titles(): string[] {
  return [...dialog().querySelectorAll('li button')].map(
    (button) => button.querySelector('span')?.textContent ?? ''
  )
}

async function type(value: string) {
  const input = dialog().querySelector<HTMLInputElement>('input[type="search"]')!
  input.value = value
  input.dispatchEvent(new Event('input', { bubbles: true }))
  await Promise.resolve()
}

describe('SessionSearchDialog', () => {
  it('lists the recents when the field is empty', () => {
    const { dispose } = mount()
    expect(dialog().textContent).toContain('Search sessions')
    expect(titles()).toEqual(['Fix the parser', 'Render the top bar', 'Write the docs'])
    dispose()
  })

  it('narrows the list as you type and says when nothing matches', async () => {
    const { dispose } = mount()
    await type('top bar')
    expect(titles()).toEqual(['Render the top bar'])
    await type('zzz')
    expect(dialog().textContent).toContain('No sessions match.')
    dispose()
  })

  it('selects a result and closes', async () => {
    const picked: string[] = []
    let closed = 0
    const { dispose } = mount({
      onSelectSession: (id) => picked.push(id),
      onClose: () => closed++
    })
    await type('docs')
    ;[...dialog().querySelectorAll<HTMLButtonElement>('li button')][0].click()
    await Promise.resolve()
    expect(picked).toEqual(['s3'])
    expect(closed).toBeGreaterThan(0)
    dispose()
  })

  it('marks a running and an awaiting session', () => {
    const { dispose } = mount({
      sessions: [
        session({ id: 's1', title: 'Fix the parser', turn_display: 'awaiting_approval' }),
        session({ id: 's2', title: 'Render the top bar', has_pending_agent: true })
      ]
    })
    const text = dialog().textContent ?? ''
    expect(text).toContain('Needs approval')
    expect(text).toContain('Running')
    dispose()
  })

  it('renders nothing while closed', () => {
    const { dispose } = mount({ open: false })
    expect(document.body.querySelector('[role="dialog"]')).toBeNull()
    dispose()
  })
})
