import { createSignal, Show } from 'solid-js'

import styles from './ClampedText.module.css'

/** Lines shown before a long text folds. */
export const CLAMP_LINES = 8
/** Characters a line holds, roughly, for a text with few line breaks. */
const LINE_CHARS = 90

/**
 * Whether `text` folds at `lines`: more line breaks than that, or more
 * characters than that many lines hold.
 */
export function isLong(text: string, lines = CLAMP_LINES): boolean {
  return text.split('\n').length > lines || text.length > lines * LINE_CHARS
}

/**
 * A block of text, such as a review comment, folded to its first lines when it
 * is long, with **Show more** and **Show less**. Short text shows whole, with
 * no button.
 */
export function ClampedText(props: {
  text: string
  /** The text's own class: type, colour, wrapping. */
  class?: string
  lines?: number
  testId?: string
}) {
  const [open, setOpen] = createSignal(false)
  const lines = () => props.lines ?? CLAMP_LINES
  const long = () => isLong(props.text, lines())
  const folded = () => long() && !open()
  return (
    <div class={styles.wrap}>
      <p
        class={folded() ? `${props.class ?? ''} ${styles.clamped}` : props.class}
        style={folded() ? { '--clamp-lines': String(lines()) } : undefined}
        data-testid={props.testId}
        data-folded={folded() ? '' : undefined}
      >
        {props.text}
      </p>
      <Show when={long()}>
        <button
          type="button"
          class={styles.toggle}
          aria-expanded={open()}
          data-testid={props.testId ? `${props.testId}-toggle` : undefined}
          onClick={(event) => {
            // Inside a <details> or a row, the click is the button's alone.
            event.stopPropagation()
            setOpen(!open())
          }}
        >
          {open() ? 'Show less' : 'Show more'}
        </button>
      </Show>
    </div>
  )
}
