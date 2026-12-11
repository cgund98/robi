import type { JSX } from 'solid-js'

import styles from './Spinner.module.css'

/** A small ring in the text colour, for work in flight. Decorative: say what runs in words. */
export function Spinner(props: { class?: string }) {
  return (
    <span
      class={props.class ? `${styles.spinner} ${props.class}` : styles.spinner}
      aria-hidden="true"
      data-testid="spinner"
    />
  )
}

/** A spinner before its words, for a busy button or a reading line. */
export function Busy(props: { children: JSX.Element }) {
  return (
    <span class={styles.busy}>
      <Spinner />
      {props.children}
    </span>
  )
}
