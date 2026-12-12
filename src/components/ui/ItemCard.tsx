import { Show, type JSX } from 'solid-js'

import { ChevronRight } from './icons'
import styles from './ItemCard.module.css'

/**
 * The parts of a card that lists items as collapsed rows: sent pull request
 * feedback, and a code review's findings. The card's own box, with its width,
 * place, and fill, belongs to the caller.
 */

/** The top line: an icon, what the card is, what it is about, and a count. */
export function ItemHeader(props: {
  icon: JSX.Element
  heading: JSX.Element
  title: string
  children: JSX.Element
}) {
  return (
    <div class={styles.header}>
      {props.icon}
      <span class={styles.heading}>{props.heading}</span>
      <span class={styles.title} title={props.title}>
        {props.title}
      </span>
      <span class={styles.count}>{props.children}</span>
    </div>
  )
}

export function ItemList(props: { children: JSX.Element }) {
  return <div class={styles.entries}>{props.children}</div>
}

/** One item: a chip, who or where, and a first line. It opens to its detail. */
export function ItemRow(props: {
  chip: string
  tone?: 'danger' | 'warn' | 'muted'
  lead?: string
  place?: JSX.Element
  preview: string
  testId?: string
  /** Where the row starts, and who to tell. Without them it starts closed. */
  open?: boolean
  onToggle?: (open: boolean) => void
  children: JSX.Element
}) {
  return (
    <details
      class={styles.entry}
      data-testid={props.testId}
      open={props.open ?? false}
      onToggle={(event) => props.onToggle?.(event.currentTarget.open)}
    >
      <summary class={styles.summary}>
        <ChevronRight size={12} class={styles.chevron} aria-hidden="true" />
        <span class={props.tone ? `${styles.kind} ${styles[props.tone]}` : styles.kind}>
          {props.chip}
        </span>
        <Show when={props.lead}>{(lead) => <span class={styles.author}>{lead()}</span>}</Show>
        <Show when={props.place}>
          <span class={styles.place}>{props.place}</span>
        </Show>
        <span class={styles.preview}>{props.preview}</span>
      </summary>
      <div class={styles.detail}>{props.children}</div>
    </details>
  )
}
