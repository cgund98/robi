import { createEffect, createMemo, createSignal, For, onCleanup, onMount, Show } from 'solid-js'

import type { ChatMessage } from '../../api/messages'
import { imageUrl } from '../../api/messages'
import type { AgentMode, Worktree } from '../../api/sessions'
import type { AgentPhase } from '../../state/chatStore'
import type { AttachmentMeta } from './textAttachments'
import { pinnedAfterScroll } from './transcriptFollow'
import { formatElapsed, pendingSeconds, workedLabel } from './turnDuration'
import { WorktreeSetupItem } from './WorktreeSetupItem'
import styles from './Transcript.module.css'
import { AssistantMarkdown } from './AssistantMarkdown'
import { AttachmentChip } from './AttachmentChip'
import { FeedbackMessage } from './FeedbackMessage'
import { parseFeedbackMessage } from './feedbackParse'
import { CopyMarkdownButton } from './CopyMarkdownButton'
import { ManageWorktreesButton } from './ManageWorktreesButton'
import { ChevronDown, ChevronRight } from '../../components/ui/icons'
import { ReviewReport } from './ReviewReport'
import { reviewView } from './reviewView'
import { createOpen, ToolCallCard } from './ToolCallCard'
import type { ChatToolCall } from './toolCallView'
import { runLabel, turnItems, type TurnItem } from './toolRuns'

const FOLLOW_THRESHOLD = 48

function groupTurns(messages: ChatMessage[]): ChatMessage[][] {
  const groups: ChatMessage[][] = []
  for (const message of messages) {
    if (message.role === 'user' || groups.length === 0) {
      groups.push([message])
    } else {
      groups[groups.length - 1].push(message)
    }
  }
  return groups
}

function turnStillOpen(group: ChatMessage[], last: boolean, phase: AgentPhase): boolean {
  if (!last) {
    return false
  }
  if (phase !== 'idle') {
    return true
  }
  return group.some((message) =>
    message.tool_calls.some(
      (call) => call.approval_status === 'pending' && call.execution_status === 'not_started'
    )
  )
}

function activityLabel(phase: AgentPhase): string | null {
  if (phase === 'thinking') {
    return 'Thinking'
  }
  if (phase === 'responding') {
    return 'Responding'
  }
  return null
}

export function Transcript(props: {
  messages: ChatMessage[]
  sessionId?: string | null
  echo: string | null
  echoFiles?: AttachmentMeta[]
  phase: AgentPhase
  mode: AgentMode
  deciding: boolean
  onDecide: (callId: string, decision: 'approve' | 'reject') => void
  /** Why the last turn failed. Shown under the last row until the next instruction. */
  error?: string | null
  /** The session's worktree. While it is being made, a setup card ends the list. */
  worktree?: Worktree | null
}) {
  let scroller: HTMLDivElement | undefined
  let pinned = true
  let adjusting = 0
  let lastTop = 0
  let lastHeight = 0
  let headId = ''
  const turns = createMemo(() => groupTurns(props.messages))
  const turnById = createMemo(() => {
    const map = new Map<string, ChatMessage[]>()
    for (const group of turns()) {
      const id = group[0]?.id
      if (id) {
        map.set(id, group)
      }
    }
    return map
  })
  const turnIds = createMemo(() =>
    turns().flatMap((group) => {
      const id = group[0]?.id
      return id ? [id] : []
    })
  )
  const lastTurnId = createMemo(() => {
    const groups = turns()
    return groups[groups.length - 1]?.[0]?.id
  })
  const anchorId = () => (props.echo ? undefined : props.messages[props.messages.length - 1]?.id)

  const follow = (retry = true) => {
    const node = scroller
    if (!node) {
      return
    }
    const nextHead = props.messages[0]?.id ?? ''
    if (headId !== nextHead) {
      headId = nextHead
      pinned = true
    }
    if (!pinned) {
      return
    }
    const next = node.scrollHeight - node.clientHeight
    if (next <= node.scrollTop + 1) {
      return
    }
    adjusting += 1
    node.scrollTop = next
    lastTop = node.scrollTop
    lastHeight = node.scrollHeight
    window.requestAnimationFrame(() => {
      adjusting = Math.max(0, adjusting - 1)
      if (retry) {
        follow(false)
      }
    })
  }

  onMount(() => {
    const node = scroller
    if (!node) {
      return
    }
    const onScroll = () => {
      const top = node.scrollTop
      const height = node.scrollHeight
      const previousTop = lastTop
      const previousHeight = lastHeight
      lastTop = top
      lastHeight = height
      if (adjusting > 0) {
        return
      }
      const stay = pinnedAfterScroll({
        pinned,
        scrollTop: top,
        previousScrollTop: previousTop,
        scrollHeight: height,
        previousScrollHeight: previousHeight,
        clientHeight: node.clientHeight,
        threshold: FOLLOW_THRESHOLD
      })
      pinned = stay
      if (stay && height > previousHeight + 1) {
        follow()
      }
    }
    const onWheel = (event: WheelEvent) => {
      if (event.deltaY >= 0) {
        return
      }
      pinned = false
    }
    node.addEventListener('scroll', onScroll, { passive: true })
    node.addEventListener('wheel', onWheel, { passive: true })
    const content = node.firstElementChild
    const observer =
      content && typeof ResizeObserver !== 'undefined' ? new ResizeObserver(() => follow()) : null
    if (content && observer) {
      observer.observe(content)
    }
    onCleanup(() => {
      node.removeEventListener('scroll', onScroll)
      node.removeEventListener('wheel', onWheel)
      observer?.disconnect()
    })
  })

  createEffect(() => {
    props.messages
    props.echo
    props.phase
    follow()
  })

  return (
    <div class={styles.transcript} ref={scroller}>
      <ul class={styles.list}>
        <For each={turnIds()}>
          {(id) => (
            <TurnView
              group={turnById().get(id) ?? []}
              sessionId={props.sessionId}
              last={id === lastTurnId()}
              followed={id !== lastTurnId() || Boolean(props.echo)}
              phase={props.phase}
              deciding={props.deciding}
              onDecide={props.onDecide}
            />
          )}
        </For>
        <Show when={props.echo}>
          <li class={styles.user}>
            <Show when={(props.echoFiles ?? []).length > 0}>
              <div class={styles.files}>
                <For each={props.echoFiles ?? []}>
                  {(file) => (
                    <AttachmentChip
                      name={file.name}
                      path={file.path}
                      startLine={file.startLine}
                      endLine={file.endLine}
                    />
                  )}
                </For>
              </div>
            </Show>
            {props.echo}
          </li>
        </Show>
        <Show
          when={props.sessionId && props.worktree?.state === 'preparing' ? props.worktree : null}
        >
          {(worktree) => <WorktreeSetupItem sessionId={props.sessionId!} worktree={worktree()} />}
        </Show>
        <ActivityLine phase={props.phase} anchorId={anchorId()} />
        <Show when={props.error}>
          {(message) => (
            <li class={styles.turnError} role="alert">
              {message()}
              <ManageWorktreesButton error={message()} />
            </li>
          )}
        </Show>
      </ul>
    </div>
  )
}

function TurnView(props: {
  group: ChatMessage[]
  sessionId?: string | null
  last: boolean
  /** A user message comes after this turn, or is being sent: its last run folds. */
  followed: boolean
  phase: AgentPhase
  deciding: boolean
  onDecide: (callId: string, decision: 'approve' | 'reject') => void
}) {
  const assistant = createMemo(() => props.group.filter((message) => message.role === 'assistant'))
  const items = createMemo(() => turnItems(props.group, props.phase, props.followed))
  const itemById = createMemo(() => new Map(items().map((item) => [item.id, item])))
  const start = () => props.group.find((message) => message.role === 'user')
  const end = () => props.group[props.group.length - 1]
  const open = () => turnStillOpen(props.group, props.last, props.phase)
  const worked = () => {
    const first = start()
    const last = end()
    if (open() || !first || !last || last.id === first.id) {
      return null
    }
    return workedLabel(first.id, last.id)
  }
  const copyText = () =>
    open()
      ? undefined
      : assistant()
          .slice()
          .reverse()
          .find((item) => item.content.trim())?.content

  return (
    <Show when={!start()?.compaction} fallback={<ContextCompactedDivider />}>
      <Show when={start()}>
        {(user) => (
          <Show
            when={parseFeedbackMessage(user().content)}
            fallback={
              <li class={styles.user}>
                <Show when={user().images && user().images!.length > 0 && props.sessionId}>
                  <div class={styles.images}>
                    <For each={user().images ?? []}>
                      {(image) => (
                        <img
                          src={imageUrl(props.sessionId!, image.id)}
                          alt=""
                          class={styles.bubble}
                        />
                      )}
                    </For>
                  </div>
                </Show>
                <Show when={user().files && user().files!.length > 0}>
                  <div class={styles.files}>
                    <For each={user().files ?? []}>
                      {(file) => (
                        <AttachmentChip
                          name={file.name}
                          path={file.path}
                          startLine={file.start_line}
                          endLine={file.end_line}
                        />
                      )}
                    </For>
                  </div>
                </Show>
                {user().content}
                <For each={user().skills ?? []}>
                  {(skill) => (
                    <details class={styles.skill}>
                      <summary>Using {skill.id}</summary>
                      <p>{skill.description}</p>
                      <p class={styles.skillPath}>{skill.directory}</p>
                      <pre>{skill.body}</pre>
                    </details>
                  )}
                </For>
              </li>
            }
          >
            {(feedback) => <FeedbackMessage message={feedback()} />}
          </Show>
        )}
      </Show>
      <Show when={assistant().length > 0}>
        <li class={styles.turn}>
          <For each={items().map((item) => item.id)}>
            {(id) => (
              <Show when={itemById().get(id)}>
                {(item) => (
                  <TurnItemView
                    item={item()}
                    streaming={open() && assistant()[assistant().length - 1]?.id === id}
                    sessionId={props.sessionId}
                    phase={props.phase}
                    deciding={props.deciding}
                    onDecide={props.onDecide}
                  />
                )}
              </Show>
            )}
          </For>
          <TurnFooter worked={worked()} text={copyText()} />
        </li>
      </Show>
    </Show>
  )
}

function TurnItemView(props: {
  item: TurnItem
  /** The newest reply of a turn still running. Its paths link once it ends. */
  streaming: boolean
  sessionId?: string | null
  phase: AgentPhase
  deciding: boolean
  onDecide: (callId: string, decision: 'approve' | 'reject') => void
}) {
  // Compared by content: a refetch of the message must not close open findings.
  const review = createMemo(
    () => (props.item.kind === 'review' ? reviewView(props.item.call) : null),
    null,
    { equals: (before, after) => JSON.stringify(before) === JSON.stringify(after) }
  )
  return (
    <Show
      when={props.item.kind === 'run' ? props.item : null}
      fallback={
        <Show
          when={review()}
          fallback={
            <div class={styles.prose}>
              <AssistantMarkdown
                text={props.item.kind === 'text' ? props.item.message.content : ''}
                sessionId={props.sessionId ?? null}
                linkPaths={!props.streaming}
              />
            </div>
          }
        >
          {(view) => (
            <ReviewReport
              view={view()}
              callId={props.item.kind === 'review' ? props.item.call.id : ''}
              sessionId={props.sessionId ?? null}
            />
          )}
        </Show>
      }
    >
      {(run) => (
        <ToolRun
          id={run().id}
          calls={run().calls}
          folded={run().folded}
          sessionId={props.sessionId}
          phase={props.phase}
          deciding={props.deciding}
          onDecide={props.onDecide}
        />
      )}
    </Show>
  )
}

/**
 * Tool calls with no reply text between them. Once a reply follows, the run folds
 * to one line that a click opens; a click is remembered like a card's own.
 */
function ToolRun(props: {
  id: string
  calls: ChatToolCall[]
  folded: boolean
  sessionId?: string | null
  phase: AgentPhase
  deciding: boolean
  onDecide: (callId: string, decision: 'approve' | 'reject') => void
}) {
  const [expanded, setExpanded] = createOpen(props.id)
  const label = () => runLabel(props.calls, props.phase)
  const callById = createMemo(() => new Map(props.calls.map((call) => [call.id, call])))
  const cards = () => (
    <For each={props.calls.map((call) => call.id)}>
      {(id) => (
        <Show when={callById().get(id)}>
          {(call) => (
            <ToolCallCard
              call={call()}
              sessionId={props.sessionId}
              phase={props.phase}
              busy={props.deciding}
              onDecide={(decision) => props.onDecide(call().id, decision)}
            />
          )}
        </Show>
      )}
    </For>
  )
  return (
    <Show when={props.folded} fallback={cards()}>
      <button
        type="button"
        class={styles.run}
        aria-expanded={expanded()}
        onClick={() => setExpanded((current) => !current)}
      >
        <span class={styles.runText}>
          {label().text}
          <Show when={label().rejected > 0}>
            <span class={styles.runRejected}>, {label().rejected} rejected</span>
          </Show>
          <Show when={label().failed > 0}>
            <span class={styles.runFailed}>, {label().failed} failed</span>
          </Show>
        </span>
        <Show
          when={expanded()}
          fallback={<ChevronRight class={styles.runChevron} size={12} aria-hidden={true} />}
        >
          <ChevronDown class={styles.runChevron} size={12} aria-hidden={true} />
        </Show>
      </button>
      <Show when={expanded()}>
        <div class={styles.runBody}>{cards()}</div>
      </Show>
    </Show>
  )
}

function TurnFooter(props: { worked: string | null; text: string | undefined }) {
  return (
    <Show when={props.worked || props.text}>
      <div class={styles.footer}>
        <span class={styles.worked}>{props.worked}</span>
        <Show when={props.text}>{(text) => <CopyMarkdownButton text={text()} />}</Show>
      </div>
    </Show>
  )
}

function ContextCompactedDivider() {
  return (
    <li class={styles.compacted} role="separator">
      <span class={styles.compactedLabel}>Context compacted</span>
    </li>
  )
}

function ThinkingDots() {
  const [count, setCount] = createSignal(1)
  const [reduced, setReduced] = createSignal(false)
  onMount(() => {
    const media = window.matchMedia('(prefers-reduced-motion: reduce)')
    const apply = () => setReduced(media.matches)
    apply()
    media.addEventListener('change', apply)
    onCleanup(() => media.removeEventListener('change', apply))
  })
  createEffect(() => {
    if (reduced()) {
      return
    }
    const id = window.setInterval(() => setCount((current) => (current % 3) + 1), 400)
    onCleanup(() => window.clearInterval(id))
  })
  return (
    <span class={styles.dots} aria-hidden="true">
      {reduced() ? '...' : '.'.repeat(count())}
    </span>
  )
}

function ActivityLine(props: { phase: AgentPhase; anchorId: string | undefined }) {
  const label = () => activityLabel(props.phase)
  const [now, setNow] = createSignal(Date.now())
  const [localStart, setLocalStart] = createSignal<number | null>(null)
  createEffect(() => {
    if (!label()) {
      return
    }
    const refresh = () => setNow(Date.now())
    const frame = window.requestAnimationFrame(refresh)
    const id = window.setInterval(refresh, 1000)
    const startFrame = window.requestAnimationFrame(() => setLocalStart(Date.now()))
    onCleanup(() => {
      window.cancelAnimationFrame(frame)
      window.cancelAnimationFrame(startFrame)
      window.clearInterval(id)
    })
  })
  const pendingText = () => {
    if (!label()) {
      return ''
    }
    const fromMessage = pendingSeconds(props.anchorId, now())
    const start = localStart()
    const fromLocal = start == null ? null : Math.floor((now() - start) / 1000)
    const pending = fromMessage ?? fromLocal
    return pending != null && pending >= 1 ? `for ${formatElapsed(pending)}` : ''
  }
  return (
    <Show when={label()}>
      {(text) => (
        <li class={styles.activity}>
          <span>
            <span aria-live="polite">{text()}</span>
            <Show when={pendingText()}>
              {' '}
              <span aria-hidden="true">{pendingText()}</span>
            </Show>
          </span>
          <ThinkingDots />
        </li>
      )}
    </Show>
  )
}
