import { For, Show } from 'solid-js'

import { ClampedText } from '../../components/ui/ClampedText'
import { MagnifyingGlass } from '../../components/ui/icons'
import { ItemHeader, ItemList, ItemRow } from '../../components/ui/ItemCard'
import { PathLink } from '../editor/PathLink'
import { createOpen, StepRow } from './ToolCallCard'
import {
  reviewFacts,
  severityCounts,
  type ReviewFinding,
  type ReviewView,
  type Severity
} from './reviewView'
import styles from './ReviewReport.module.css'

const CHIP: Record<Severity, { label: string; tone: 'danger' | 'warn' | 'muted' }> = {
  critical: { label: 'Critical', tone: 'danger' },
  major: { label: 'Major', tone: 'warn' },
  minor: { label: 'Minor', tone: 'muted' }
}

function Finding(props: { finding: ReviewFinding; openKey: string; sessionId: string | null }) {
  // Remembered like a card's own click: a transcript refresh remounts the rows.
  const [open, setOpen] = createOpen(props.openKey)
  const place = () =>
    props.finding.line ? `${props.finding.file}:${props.finding.line}` : props.finding.file
  return (
    <ItemRow
      chip={CHIP[props.finding.severity].label}
      tone={CHIP[props.finding.severity].tone}
      place={
        <PathLink
          candidate={{ path: props.finding.file, line: props.finding.line }}
          sessionId={props.sessionId}
        >
          {place()}
        </PathLink>
      }
      preview={props.finding.title}
      testId="review-finding"
      open={open()}
      onToggle={setOpen}
    >
      <p class={styles.findingTitle}>{props.finding.title}</p>
      <ClampedText text={props.finding.detail} class={styles.body} />
      <Show when={props.finding.suggestion}>
        <p class={styles.label}>Suggestion</p>
        <ClampedText text={props.finding.suggestion} class={styles.body} />
      </Show>
    </ItemRow>
  )
}

/**
 * A finished code review: the verdict, one collapsed row per finding, and how
 * the review was done. The text came from a model that read the project, so it
 * is drawn as plain text. A review that stopped early says so in the header and
 * never reads as clean.
 */
export function ReviewReport(props: {
  view: ReviewView
  callId: string
  sessionId: string | null
}) {
  const compared = () =>
    props.view.base ? `${props.view.base.slice(0, 7)} → working tree` : 'working tree'
  const clean = () => props.view.complete && props.view.findings.length === 0
  return (
    <section class={styles.card} aria-label="Code review" data-testid="review-report">
      <ItemHeader
        icon={<MagnifyingGlass size={13} aria-hidden="true" />}
        heading="Code review"
        title={compared()}
      >
        <Show
          when={props.view.complete}
          fallback={<span class={styles.incomplete}>Incomplete</span>}
        >
          {clean() ? 'No problems found' : severityCounts(props.view.findings)}
        </Show>
      </ItemHeader>
      <Show when={!props.view.complete}>
        <p class={styles.notice}>The review stopped before it finished.</p>
      </Show>
      <Show when={props.view.summary}>
        <div class={styles.summary}>
          <ClampedText text={props.view.summary} class={styles.body} testId="review-summary" />
        </div>
      </Show>
      <For each={props.view.warnings}>
        {(warning) => <p class={`${styles.notice} ${styles.warning}`}>{warning}</p>}
      </For>
      <Show when={props.view.findings.length > 0}>
        <ItemList>
          <For each={props.view.findings}>
            {(finding, index) => (
              <Finding
                finding={finding}
                openKey={`${props.callId}:finding:${index()}`}
                sessionId={props.sessionId}
              />
            )}
          </For>
        </ItemList>
      </Show>
      <details class={styles.facts}>
        <summary>{reviewFacts(props.view)}</summary>
        <ul class={styles.steps}>
          <For each={props.view.steps}>{(step) => <StepRow step={step} />}</For>
        </ul>
        <For each={props.view.denied}>{(line) => <p class={styles.denied}>Denied: {line}</p>}</For>
      </details>
    </section>
  )
}
