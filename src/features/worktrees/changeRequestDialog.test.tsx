import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../api/changeRequests', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/changeRequests')>()),
  draftChangeRequest: vi.fn(),
  openChangeRequest: vi.fn(),
  linkChangeRequest: vi.fn()
}))

import {
  draftChangeRequest,
  linkChangeRequest,
  openChangeRequest,
  type ChangeRequest,
  type ChangeRequestStatus
} from '../../api/changeRequests'
import { ChangeRequestDialog } from './ChangeRequestDialog'

const status: ChangeRequestStatus = {
  branch: 'ENG-1',
  remote: 'origin',
  forge: 'github',
  noun: 'pull request',
  host: 'github.com',
  project: 'acme/app',
  unavailable: null,
  unavailable_fix: null,
  pushed: false,
  ahead: 0,
  uncommitted: 0,
  default_target: 'main',
  draft_default: true,
  change_request: null
}

const opened: ChangeRequest = {
  forge: 'github',
  host: 'github.com',
  project: 'acme/app',
  number: 7,
  url: 'https://github.com/acme/app/pull/7',
  source_branch: 'ENG-1',
  target_branch: 'main',
  title: 'ENG-1: Retry',
  state: 'draft',
  last_synced_at: null
}

const mounted: (() => void)[] = []

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await Promise.resolve()
  }
}

function mount(view: () => unknown) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(render(view as never, container))
}

function field<T extends HTMLElement>(id: string): T {
  return document.querySelector<T>(`[data-testid="${id}"]`)!
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  vi.mocked(openChangeRequest).mockReset()
})

describe('ChangeRequestDialog', () => {
  it('fills the draft, then opens with the setting as the draft default', async () => {
    vi.mocked(draftChangeRequest).mockResolvedValue({
      title: 'ENG-1: Retry',
      body: '## Summary\nRetries.',
      target: 'main'
    })
    vi.mocked(openChangeRequest).mockResolvedValue(opened)
    const events: string[] = []
    mount(() => (
      <ChangeRequestDialog
        sessionId="s1"
        mode="open"
        status={status}
        onClose={() => events.push('close')}
        onChanged={() => events.push('changed')}
      />
    ))
    await settle()
    expect(field<HTMLInputElement>('change-request-title').value).toBe('ENG-1: Retry')
    expect(field<HTMLTextAreaElement>('change-request-body').value).toBe('## Summary\nRetries.')
    expect(field<HTMLInputElement>('change-request-draft').checked).toBe(true)
    expect(document.body.textContent).toContain('The branch is pushed first.')
    field<HTMLButtonElement>('change-request-submit').click()
    await settle()
    expect(openChangeRequest).toHaveBeenCalledWith('s1', {
      title: 'ENG-1: Retry',
      body: '## Summary\nRetries.',
      target: 'main',
      draft: true
    })
    expect(events).toEqual(['changed', 'close'])
  })

  it('keeps what the user typed when the draft lands late', async () => {
    let land: (value: { title: string; body: string; target: string }) => void = () => {}
    vi.mocked(draftChangeRequest).mockReturnValue(new Promise((resolve) => (land = resolve)))
    mount(() => (
      <ChangeRequestDialog
        sessionId="s1"
        mode="open"
        status={status}
        onClose={() => {}}
        onChanged={() => {}}
      />
    ))
    const title = field<HTMLInputElement>('change-request-title')
    title.value = 'Mine'
    title.dispatchEvent(new InputEvent('input', { bubbles: true }))
    land({ title: 'Model', body: 'Body', target: 'main' })
    await settle()
    expect(field<HTMLInputElement>('change-request-title').value).toBe('Mine')
  })

  it('links by URL and shows a refusal', async () => {
    vi.mocked(linkChangeRequest).mockRejectedValue(
      new Error('pull request #8 is for the branch other, not ENG-1')
    )
    mount(() => (
      <ChangeRequestDialog
        sessionId="s1"
        mode="link"
        status={status}
        onClose={() => {}}
        onChanged={() => {}}
      />
    ))
    const input = field<HTMLInputElement>('change-request-reference')
    input.value = 'https://github.com/acme/app/pull/8'
    input.dispatchEvent(new InputEvent('input', { bubbles: true }))
    await settle()
    field<HTMLButtonElement>('change-request-submit').click()
    await settle()
    expect(linkChangeRequest).toHaveBeenCalledWith('s1', 'https://github.com/acme/app/pull/8')
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('for the branch other')
  })
})
