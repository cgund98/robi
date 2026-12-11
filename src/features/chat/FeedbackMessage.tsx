import { For, Show } from 'solid-js'

import { ClampedText } from '../../components/ui/ClampedText'
import { ChevronRight, GitPullRequest } from '../../components/ui/icons'
import {
  firstLine,
  kindLabel,
  placeLabel,
  type FeedbackEntry,
  type FeedbackMessage as Parsed
} from './feedbackParse'
import styles from './FeedbackMessage.module.css'

function Entry(props: { entry: FeedbackEntry }) {
  const isCheck = () => props.entry.attrs.kind === 'check'
  const link = () => props.entry.attrs.url ?? props.entry.details
  return (
    <details class={styles.entry} data-testid="feedback-entry">
      <summary class={styles.summary}>
        <ChevronRight size={12} class={styles.chevron} aria-hidden="true" />
        <span class={isCheck() ? `${styles.kind} ${styles.failing}` : styles.kind}>
          {kindLabel(props.entry)}
        </span>
        <Show when={!isCheck()}>
          <span class={styles.author}>{props.entry.attrs.author}</span>
        </Show>
        <Show when={placeLabel(props.entry)}>
          {(place) => <span class={styles.place}>{place()}</span>}
        </Show>
        <span class={styles.preview}>{firstLine(props.entry)}</span>
      </summary>
      <div class={styles.detail}>
        <Show when={props.entry.hunk}>{(hunk) => <pre class={styles.code}>{hunk()}</pre>}</Show>
        <Show when={props.entry.body}>
          {(body) => <ClampedText text={body()} class={styles.body} testId="feedback-entry-body" />}
        </Show>
        <Show when={props.entry.log}>
          {(log) => (
            <>
              <p class={styles.label}>Log excerpt</p>
              <pre class={styles.code}>{log()}</pre>
            </>
          )}
        </Show>
        <Show when={link()}>
          {(url) => (
            <a class={styles.link} href={url()} target="_blank" rel="noreferrer">
              Open on the pull request
            </a>
          )}
        </Show>
      </div>
    </details>
  )
}

/**
 * The message the feedback panel sent, drawn as a card of collapsed items in
 * the user's place in the transcript: the pull request, then one row per item
 * with its kind, author, place, and first line. A row opens to the diff hunk,
 * the full text, and a check's log excerpt. The framing the agent was given
 * folds under the items.
 */
export function FeedbackMessage(props: { message: Parsed }) {
  const count = () => props.message.entries.length
  return (
    <li class={styles.card} data-testid="feedback-message">
      <div class={styles.header}>
        <GitPullRequest size={13} aria-hidden="true" />
        <span class={styles.heading}>Review feedback on #{props.message.number}</span>
        <span class={styles.title} title={props.message.title}>
          {props.message.title}
        </span>
        <span class={styles.count}>
          {count()} {count() === 1 ? 'item' : 'items'}
        </span>
      </div>
      <div class={styles.entries}>
        <For each={props.message.entries}>{(entry) => <Entry entry={entry} />}</For>
      </div>
      <details class={styles.preamble}>
        <summary>What the agent was told</summary>
        <p>{props.message.preamble}</p>
      </details>
    </li>
  )
}
