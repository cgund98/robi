import { For, Show } from 'solid-js'

import { ClampedText } from '../../components/ui/ClampedText'
import { GitPullRequest } from '../../components/ui/icons'
import { ItemHeader, ItemList, ItemRow } from '../../components/ui/ItemCard'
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
    <ItemRow
      chip={kindLabel(props.entry)}
      tone={isCheck() ? 'danger' : undefined}
      lead={isCheck() ? undefined : props.entry.attrs.author}
      place={placeLabel(props.entry) || undefined}
      preview={firstLine(props.entry)}
      testId="feedback-entry"
    >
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
    </ItemRow>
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
      <ItemHeader
        icon={<GitPullRequest size={13} aria-hidden="true" />}
        heading={<>Review feedback on #{props.message.number}</>}
        title={props.message.title}
      >
        {count()} {count() === 1 ? 'item' : 'items'}
      </ItemHeader>
      <ItemList>
        <For each={props.message.entries}>{(entry) => <Entry entry={entry} />}</For>
      </ItemList>
      <details class={styles.preamble}>
        <summary>What the agent was told</summary>
        <p>{props.message.preamble}</p>
      </details>
    </li>
  )
}
