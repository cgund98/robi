import { render } from 'solid-js/web'
import { afterEach, describe, expect, it } from 'vitest'

import { ClampedText, isLong } from './ClampedText'

const mounted: (() => void)[] = []

function mount(text: string) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(render(() => <ClampedText text={text} testId="body" />, container))
  return container
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
})

describe('ClampedText', () => {
  it('folds by line breaks or by length', () => {
    expect(isLong('one\ntwo')).toBe(false)
    expect(isLong(Array.from({ length: 9 }, (_, i) => `line ${i}`).join('\n'))).toBe(true)
    expect(isLong('x'.repeat(721))).toBe(true)
    expect(isLong('x'.repeat(720))).toBe(false)
  })

  it('shows short text whole, with no button', () => {
    const container = mount('Rename this.')
    const body = container.querySelector('[data-testid="body"]')!
    expect(body.textContent).toBe('Rename this.')
    expect(body.hasAttribute('data-folded')).toBe(false)
    expect(container.querySelector('[data-testid="body-toggle"]')).toBeNull()
  })

  it('folds long text, and opens and folds it again', () => {
    const text = Array.from({ length: 20 }, (_, i) => `point ${i}`).join('\n')
    const container = mount(text)
    const body = container.querySelector<HTMLElement>('[data-testid="body"]')!
    const toggle = container.querySelector<HTMLButtonElement>('[data-testid="body-toggle"]')!
    // The whole text is there to copy and search; only the view folds.
    expect(body.textContent).toBe(text)
    expect(body.hasAttribute('data-folded')).toBe(true)
    expect(body.style.getPropertyValue('--clamp-lines')).toBe('8')
    expect(toggle.textContent).toBe('Show more')
    expect(toggle.getAttribute('aria-expanded')).toBe('false')

    toggle.click()
    expect(body.hasAttribute('data-folded')).toBe(false)
    expect(toggle.textContent).toBe('Show less')
    expect(toggle.getAttribute('aria-expanded')).toBe('true')
    toggle.click()
    expect(body.hasAttribute('data-folded')).toBe(true)
  })
})
