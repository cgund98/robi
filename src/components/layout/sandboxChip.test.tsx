import { render } from 'solid-js/web'
import { afterEach, describe, expect, it } from 'vitest'

import { SandboxChip } from './SandboxChip'

const mounted: (() => void)[] = []

function mount(view: () => unknown) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(render(view as never, container))
  return container
}

afterEach(() => {
  for (const dispose of mounted.splice(0)) {
    dispose()
  }
})

describe('SandboxChip', () => {
  it('names a stored value', () => {
    const container = mount(() => <SandboxChip mechanism="microvm" source="override" />)
    expect(container.querySelector('[data-testid="sandbox-chip"]')!.textContent).toBe('MicroVM')
  })

  it('says Default while a session has no value, and explains where it comes from', () => {
    const container = mount(() => <SandboxChip mechanism={null} source="default" />)
    const chip = container.querySelector('[data-testid="sandbox-chip"]')!
    expect(chip.textContent).toBe('Default')
    expect(chip.getAttribute('title')).toContain('the first sandboxed command decides')
  })

  it('says an override was chosen at create, and that a new chat is needed', () => {
    const container = mount(() => <SandboxChip mechanism="container" source="override" />)
    const chip = container.querySelector('[data-testid="sandbox-chip"]')!
    expect(chip.textContent).toBe('Container')
    expect(chip.getAttribute('title')).toContain('chosen when this chat was created')
    expect(chip.getAttribute('title')).toContain('start a new chat')
  })

  it('says a stored default came from the settings when the first command ran', () => {
    const container = mount(() => <SandboxChip mechanism="os" source="default" />)
    expect(
      container.querySelector('[data-testid="sandbox-chip"]')!.getAttribute('title')
    ).toContain('when this chat first ran a command')
  })
})
