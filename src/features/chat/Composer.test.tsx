import { render } from 'solid-js/web'
import { afterEach, describe, expect, it } from 'vitest'

import { Composer } from './Composer'
import { readComposerDraft } from '../../state/composerDrafts'
import { requestComposerAttachment } from '../../state/composerAttachments'
import type { FileAttachment } from './textAttachments'

let dispose: (() => void) | undefined

afterEach(() => {
  dispose?.()
  dispose = undefined
  document.body.textContent = ''
})

function mount(draftKey: string, attachment?: FileAttachment) {
  if (attachment) {
    requestComposerAttachment(draftKey, attachment)
  }
  const container = document.createElement('div')
  document.body.appendChild(container)
  dispose = render(
    () => (
      <Composer
        disabled={false}
        onSubmit={async () => true}
        models={[]}
        mode="agent"
        modelId={null}
        effort={null}
        defaultModelId="stub-model"
        defaultEffort={null}
        onModeChange={() => {}}
        onModelChange={() => {}}
        onEffortChange={() => {}}
        messages={[]}
        draftKey={draftKey}
      />
    ),
    container
  )
  const field = () => {
    const textarea = container.querySelector('textarea')
    if (!(textarea instanceof HTMLTextAreaElement)) {
      throw new Error('no textarea')
    }
    return textarea
  }
  const type = (value: string) => {
    const textarea = field()
    textarea.value = value
    textarea.dispatchEvent(new Event('input', { bubbles: true }))
  }
  return { container, field, type }
}

function chord(): KeyboardEvent {
  return new KeyboardEvent('keydown', { key: 'k', metaKey: true, shiftKey: true, bubbles: true })
}

// Kobalte keeps the content mounted after a close and marks it `data-closed`,
// so an open dialog is the one without the attribute.
function dialog(): Element | null {
  return document.querySelector('[role="dialog"]:not([data-closed])')
}

function button(label: string): HTMLButtonElement {
  const match = [...document.querySelectorAll('[role="dialog"] button')].find(
    (node) => node.textContent?.trim() === label
  )
  if (!(match instanceof HTMLButtonElement)) {
    throw new Error(`no ${label} button`)
  }
  return match
}

const attachment: FileAttachment = {
  name: 'notes.md',
  path: 'docs/notes.md',
  contentBase64: 'aGVsbG8=',
  size: 5
}

describe('Composer clear shortcut', () => {
  it('asks before clearing and leaves the text on cancel', () => {
    const { type } = mount('clear-cancel')
    type('draft text')
    expect(readComposerDraft('clear-cancel')).toBe('draft text')

    window.dispatchEvent(chord())
    expect(dialog()?.textContent).toContain('Clear composer')
    expect(dialog()?.textContent).toContain('The text will be removed.')

    button('Cancel').click()
    expect(dialog()).toBeNull()
    expect(readComposerDraft('clear-cancel')).toBe('draft text')
  })

  it('empties the field, the draft, and the attachments on clear', () => {
    const { container, field, type } = mount('clear-confirm', attachment)
    type('draft text')
    expect(container.textContent).toContain('notes.md')

    window.dispatchEvent(chord())
    expect(dialog()?.textContent).toContain('The text and 1 attachment will be removed.')

    button('Clear').click()
    expect(dialog()).toBeNull()
    expect(field().value).toBe('')
    expect(readComposerDraft('clear-confirm')).toBe('')
    expect(container.textContent).not.toContain('notes.md')
  })

  it('opens nothing when the composer is empty', () => {
    mount('clear-empty')
    window.dispatchEvent(chord())
    expect(dialog()).toBeNull()
  })

  it('leaves the chord to an open dialog', () => {
    const { type } = mount('clear-guard')
    type('draft text')
    window.dispatchEvent(chord())
    const content = dialog()
    expect(content).not.toBeNull()

    const inside = chord()
    content?.dispatchEvent(inside)
    expect(inside.defaultPrevented).toBe(false)
    expect(document.querySelectorAll('[role="dialog"]:not([data-closed])')).toHaveLength(1)
  })

  it('ignores the chord without shift and a held key', () => {
    const { type } = mount('clear-modifiers')
    type('draft text')

    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', metaKey: true, bubbles: true }))
    expect(dialog()).toBeNull()

    window.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'k', metaKey: true, shiftKey: true, repeat: true })
    )
    expect(dialog()).toBeNull()
  })
})

describe('Composer on the greeting', () => {
  it('keeps the text in the field while the first send is out', async () => {
    let answer: (sent: boolean) => void = () => {}
    const container = document.createElement('div')
    document.body.appendChild(container)
    dispose = render(
      () => (
        <Composer
          disabled={false}
          placement="welcome"
          onSubmit={() => new Promise<boolean>((resolve) => (answer = resolve))}
          models={[]}
          mode="agent"
          modelId={null}
          effort={null}
          defaultModelId="stub-model"
          defaultEffort={null}
          onModeChange={() => {}}
          onModelChange={() => {}}
          onEffortChange={() => {}}
          messages={[]}
          draftKey="greeting-send"
        />
      ),
      container
    )
    const field = container.querySelector('textarea')!
    field.value = 'fix the login form'
    field.dispatchEvent(new Event('input', { bubbles: true }))

    container.querySelector<HTMLButtonElement>('button[aria-label="Send"]')!.click()
    expect(field.value).toBe('fix the login form')
    expect(readComposerDraft('greeting-send')).toBe('fix the login form')

    answer(false)
    await Promise.resolve()
    expect(field.value).toBe('fix the login form')
  })
})

describe('the worktree switch', () => {
  function mountWelcome(toggle?: {
    on: boolean
    onToggle: (on: boolean) => void
    locked?: boolean
    lockedReason?: string
  }) {
    const container = document.createElement('div')
    document.body.appendChild(container)
    dispose = render(
      () => (
        <Composer
          disabled={false}
          placement="welcome"
          onSubmit={async () => true}
          models={[]}
          mode="agent"
          modelId={null}
          effort={null}
          defaultModelId="stub-model"
          defaultEffort={null}
          onModeChange={() => {}}
          onModelChange={() => {}}
          onEffortChange={() => {}}
          messages={[]}
          draftKey="worktree-switch"
          worktreeToggle={toggle}
        />
      ),
      container
    )
    return container
  }

  it('sits just left of the attach button and reports the flip', () => {
    const flips: boolean[] = []
    const container = mountWelcome({ on: true, onToggle: (on) => flips.push(on) })
    const toggle = container.querySelector<HTMLButtonElement>('[data-testid="worktree-toggle"]')!
    expect(toggle.getAttribute('role')).toBe('switch')
    expect(toggle.getAttribute('aria-checked')).toBe('true')
    expect(toggle.nextElementSibling?.getAttribute('aria-label')).toBe('Attach a file')
    toggle.click()
    expect(flips).toEqual([false])
  })

  it('is not shown when the workspace has no worktrees', () => {
    const container = mountWelcome(undefined)
    expect(container.querySelector('[data-testid="worktree-toggle"]')).toBeNull()
  })

  it('is locked on while the chosen sandbox needs it', () => {
    const flips: boolean[] = []
    const container = mountWelcome({
      on: true,
      onToggle: (on) => flips.push(on),
      locked: true,
      lockedReason: 'MicroVM needs its own worktree, so this chat keeps one'
    })
    const toggle = container.querySelector<HTMLButtonElement>('[data-testid="worktree-toggle"]')!
    expect(toggle.getAttribute('aria-checked')).toBe('true')
    expect(toggle.getAttribute('aria-disabled')).toBe('true')
    expect(toggle.getAttribute('data-locked')).toBe('true')
    expect(toggle.disabled).toBe(true)
    expect(toggle.getAttribute('title')).toBe(
      'MicroVM needs its own worktree, so this chat keeps one'
    )
    toggle.click()
    expect(flips).toEqual([])
  })
})

describe('a draft the sandbox cannot run', () => {
  function mountBlocked(blocked: string) {
    const submitted: string[] = []
    const container = document.createElement('div')
    document.body.appendChild(container)
    dispose = render(
      () => (
        <Composer
          disabled={false}
          placement="welcome"
          blocked={blocked}
          onSubmit={async (text) => {
            submitted.push(text)
            return true
          }}
          models={[]}
          mode="agent"
          modelId={null}
          effort={null}
          defaultModelId="stub-model"
          defaultEffort={null}
          onModeChange={() => {}}
          onModelChange={() => {}}
          onEffortChange={() => {}}
          messages={[]}
          draftKey="blocked-draft"
        />
      ),
      container
    )
    const field = container.querySelector('textarea')!
    field.value = 'run the tests'
    field.dispatchEvent(new Event('input', { bubbles: true }))
    return { container, submitted }
  }

  it('says why, and keeps Send disabled', () => {
    const { container, submitted } = mountBlocked(
      'MicroVM needs its own worktree. Turn on the worktree switch to send this chat.'
    )
    expect(container.textContent).toContain('MicroVM needs its own worktree')
    const send = container.querySelector<HTMLButtonElement>('button[aria-label="Send"]')!
    expect(send.disabled).toBe(true)
    send.click()
    expect(submitted).toEqual([])
  })

  it('does not send on Enter either', () => {
    const { container, submitted } = mountBlocked('MicroVM needs its own worktree.')
    const field = container.querySelector('textarea')!
    field.dispatchEvent(
      new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })
    )
    expect(submitted).toEqual([])
  })
})
