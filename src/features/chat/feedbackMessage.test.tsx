import { render } from 'solid-js/web'
import { afterEach, describe, expect, it } from 'vitest'

import { FeedbackMessage } from './FeedbackMessage'
import { parseFeedbackMessage } from './feedbackParse'

const sent = `Review feedback on pull request #7 (Retry). Address each item below.

<feedback id="PRRT_a" kind="review_thread" author="reviewer1" path="src/retry.rs" line="40" url="https://github.com/acme/app/pull/7#r1">
This backoff never caps.
It should stop at a minute.
</feedback>
`

const mounted: (() => void)[] = []

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
})

describe('FeedbackMessage', () => {
  it('draws each item as a collapsed row', () => {
    const container = document.createElement('ul')
    document.body.appendChild(container)
    mounted.push(render(() => <FeedbackMessage message={parseFeedbackMessage(sent)!} />, container))
    const card = container.querySelector('[data-testid="feedback-message"]')!
    expect(card.textContent).toContain('Review feedback on #7')
    expect(card.textContent).toContain('1 item')
    const entry = container.querySelector<HTMLDetailsElement>('[data-testid="feedback-entry"]')!
    expect(entry.open).toBe(false)
    const summary = entry.querySelector('summary')!.textContent
    expect(summary).toContain('reviewer1')
    expect(summary).toContain('src/retry.rs:40')
    expect(summary).toContain('This backoff never caps.')
    expect(summary).not.toContain('It should stop')
    expect(entry.querySelector('a')!.getAttribute('href')).toBe(
      'https://github.com/acme/app/pull/7#r1'
    )
  })
})
