import {
  BarsBottomLeft,
  BookOpen,
  CommandLine,
  Document,
  MagnifyingGlass
} from '../../components/ui/icons'
import { createEffect, createSignal, For, on, onCleanup, Show, type JSX } from 'solid-js'

import { getToolOriginal } from '../../api/messages'
import { openLabel } from '../../state/editorStore'
import { openPath } from '../editor/open'
import { isMarkdownPath, showPreview } from '../editor/preview'
import { PathMenu } from '../editor/PathMenu'
import { type AgentPhase } from '../../state/chatStore'
import { chat } from '../../state/chatStore'
import { liveOutput } from './liveOutput'
import styles from './ToolCallCard.module.css'
import { cachedShellTokens, highlightShell, type ShellToken } from './shellHighlight'
import { isReviewCall, reviewRefusal } from './reviewView'
import {
  EDIT_VISIBLE_LINES,
  editPreview,
  editSuggestion,
  exploreSummary,
  hasDetail,
  needsDecision,
  SHELL_PREVIEW_LINES,
  shellOutputTail,
  statusOf,
  subagentCount,
  subagentStepSummary,
  subagentView,
  toolDetail,
  toolSummary,
  type RetrieveView,
  type ChatToolCall,
  type ToolSummary,
  type DiffLine,
  type EditPreview,
  type SubagentStepView
} from './toolCallView'

/** Survives a transcript refresh. A tool update replaces message objects, and Solid remounts the cards. */
const expandedToolCalls = new Map<string, boolean>()

export function createOpen(key: string, initial = false) {
  const [open, setOpenState] = createSignal(expandedToolCalls.get(key) ?? initial)
  const setOpen = (value: boolean | ((current: boolean) => boolean)) => {
    const next = typeof value === 'function' ? value(open()) : value
    expandedToolCalls.set(key, next)
    setOpenState(next)
  }
  return [open, setOpen] as const
}

export function ToolCallCard(props: {
  call: ChatToolCall
  phase: AgentPhase
  busy: boolean
  onDecide: (decision: 'approve' | 'reject') => void
  sessionId?: string | null
}) {
  const [openError, setOpenError] = createSignal<string | null>(null)
  const summary = () => toolSummary(props.call)
  const decision = () => needsDecision(props.call, props.phase)
  const preview = () => editPreview(props.call)
  const detail = () => toolDetail(props.call)
  const expandable = () =>
    (preview() != null || hasDetail(props.call) || detail()?.kind === 'shell') && !decision()
  const [open, setOpen] = createOpen(props.call.id)
  const status = () => statusOf(props.call, props.phase)
  const shellDetail = () => {
    const next = detail()
    return next?.kind === 'shell' ? next : null
  }
  /** Output so far while the call runs; the stored result once it has one. */
  const live = () => (status() === 'running' ? liveOutput(props.call.id) : null)
  const shellOutput = () => shellDetail()?.output || live()?.text || ''
  const mcpDetail = () => {
    const next = detail()
    return next?.kind === 'mcp' ? next : null
  }

  return (
    <>
      <Show
        when={!decision()}
        fallback={
          <ApprovalBody
            call={props.call}
            summary={summary()}
            detail={detail()}
            busy={props.busy}
            onDecide={props.onDecide}
            onOpenPath={(path, line) =>
              void openSelectedFile(props.sessionId ?? null, path, line, setOpenError)
            }
            onPeekPath={(path) => showPreview({ path, sessionId: props.sessionId ?? null })}
            sessionId={props.sessionId ?? null}
            openError={openError()}
          />
        }
      >
        <Show when={props.call.name === 'delegate'} fallback={null}>
          <DelegateCard call={props.call} status={status()} />
        </Show>
        <Show when={props.call.name !== 'delegate' && preview() && status() !== 'failed'}>
          <EditDiff
            expansionKey={props.call.id}
            preview={preview()!}
            onOpenPath={(path, line) =>
              void openSelectedFile(props.sessionId ?? null, path, line, setOpenError)
            }
            onPeekPath={(path) => showPreview({ path, sessionId: props.sessionId ?? null })}
            sessionId={props.sessionId ?? null}
            openError={openError()}
          />
        </Show>
        <Show
          when={
            props.call.name !== 'delegate' &&
            !(preview() && status() !== 'failed') &&
            detail()?.kind === 'shell'
              ? detail()
              : null
          }
        >
          <ShellCard
            expansionKey={props.call.id}
            summary={summary()}
            command={shellDetail()?.command ?? ''}
            output={shellOutput()}
            cut={live()?.cut ?? false}
            originalId={props.call.original_id}
            status={<StatusMark status={status()} />}
            running={status() === 'running'}
          />
        </Show>
        <Show when={detail()?.kind === 'retrieve' && props.call.name !== 'delegate'}>
          <RetrieveCard
            expansionKey={props.call.id}
            summary={summary()}
            view={(detail() as { kind: 'retrieve'; view: RetrieveView }).view}
            status={<StatusMark status={status()} />}
          />
        </Show>
        <Show
          when={
            detail()?.kind === 'mcp' && !decision() && props.call.name !== 'delegate'
              ? detail()
              : null
          }
        >
          <McpCard
            expansionKey={props.call.id}
            summary={summary()}
            args={mcpDetail()?.args ?? ''}
            output={mcpDetail()?.output ?? ''}
            originalId={props.call.original_id}
            status={<StatusMark status={status()} />}
          />
        </Show>
        <Show
          when={
            props.call.name !== 'delegate' &&
            !(preview() && status() !== 'failed') &&
            detail()?.kind !== 'shell' &&
            detail()?.kind !== 'retrieve' &&
            detail()?.kind !== 'mcp'
          }
        >
          <div class={open() && detail() ? styles.shell : styles.call}>
            <button
              type="button"
              class={`${open() && detail() ? styles.editRow : styles.row} ${status() === 'failed' ? styles.rowFailed : ''}`}
              aria-expanded={expandable() ? open() : undefined}
              aria-invalid={status() === 'failed' ? true : undefined}
              disabled={!expandable()}
              onClick={() => {
                if (expandable()) {
                  setOpen((current) => !current)
                }
              }}
            >
              <ToolIcon name={props.call.name} />
              <span class={styles.verb}>{summary().verb}</span>
              <SummaryLabel summary={summary()} />
              <StatusMark status={status()} />
            </button>
            <Show when={open() && detail()}>
              <Detail detail={detail()!} panel />
            </Show>
          </div>
        </Show>
      </Show>
    </>
  )
}

function ApprovalBody(props: {
  call: ChatToolCall
  summary: ToolSummary
  detail: ReturnType<typeof toolDetail>
  busy: boolean
  onDecide: (decision: 'approve' | 'reject') => void
  onOpenPath: (path: string, line?: number) => void
  onPeekPath: (path: string) => void
  sessionId: string | null
  openError: string | null
}) {
  const suggestion = () => editSuggestion(props.call)
  const actions = <ApprovalActions busy={props.busy} onDecide={props.onDecide} />
  return (
    <Show
      when={!suggestion()}
      fallback={
        <EditDiff
          expansionKey={props.call.id}
          preview={suggestion()!}
          actions={actions}
          onOpenPath={props.onOpenPath}
          onPeekPath={props.onPeekPath}
          sessionId={props.sessionId}
          openError={props.openError}
        />
      }
    >
      <Show
        when={props.detail?.kind !== 'shell'}
        fallback={
          <ShellCard
            expansionKey={props.call.id}
            summary={props.summary}
            command={props.detail?.kind === 'shell' ? props.detail.command : ''}
            output={props.detail?.kind === 'shell' ? props.detail.output : ''}
            originalId={props.call.original_id}
            reason={props.call.approval_reason}
            actions={actions}
            defaultOpen
          />
        }
      >
        <Show
          when={props.detail?.kind !== 'mcp'}
          fallback={
            <McpCard
              expansionKey={props.call.id}
              summary={props.summary}
              args={props.detail?.kind === 'mcp' ? props.detail.args : ''}
              output={props.detail?.kind === 'mcp' ? props.detail.output : ''}
              actions={actions}
              defaultOpen
            />
          }
        >
          <Show
            when={props.call.name === 'web_search' || props.call.name === 'web_fetch'}
            fallback={
              <div class={styles.approval}>
                <p class={styles.approvalText}>
                  <span class={styles.verb}>{props.summary.verb}</span>
                  <SummaryLabel summary={props.summary} />
                </p>
                {actions}
              </div>
            }
          >
            <div class={styles.webApproval}>
              <div class={styles.webApprovalBody}>
                <p class={styles.approvalText}>
                  <ToolIcon name={props.call.name} />
                  <span class={styles.verb}>{props.summary.verb}</span>
                  <span class={styles.target}>
                    {props.call.name === 'web_search' ? 'the web' : fetchHost(props.summary.target)}
                  </span>
                </p>
              </div>
              {actions}
            </div>
          </Show>
        </Show>
      </Show>
    </Show>
  )
}

function DelegateCard(props: { call: ChatToolCall; status: 'running' | 'failed' | null }) {
  const view = () => subagentView(props.call)
  const summary = () => toolSummary(props.call)
  const mode = () => view()?.mode ?? (isReviewCall(props.call) ? 'review' : 'explore')
  /** A finished report has its own card, so this row is a review without one. */
  const reviewLabel = () => reviewRefusal(props.call) || (view() ? subagentCount(view()!) : '')
  const [open, setOpen] = createOpen(props.call.id)
  const [answerOpen, setAnswerOpen] = createOpen(`${props.call.id}:answer`)
  return (
    <div class={styles.call}>
      <button
        type="button"
        class={`${styles.row} ${props.status === 'failed' ? styles.rowFailed : ''}`}
        aria-expanded={open()}
        onClick={() => setOpen((current) => !current)}
      >
        <Show
          when={mode() === 'explore'}
          fallback={
            <>
              <span class={styles.verb}>
                {mode() === 'general'
                  ? 'General'
                  : props.status === 'running'
                    ? 'Reviewing'
                    : 'Review'}
              </span>
              <Show when={mode() === 'review' && reviewLabel()}>
                <span class={styles.exploreSummary}>{reviewLabel()}</span>
              </Show>
              <StatusMark status={props.status} />
            </>
          }
        >
          <span class={styles.exploreSummary}>
            {view() ? exploreSummary(view()!) : 'Exploring'}
          </span>
        </Show>
      </button>
      <Show when={open()}>
        <div class={styles.delegate}>
          <Show when={view()?.description || summary().target}>
            <p class={styles.delegateTitle}>{view()?.description || summary().target}</p>
          </Show>
          <Show when={props.status === 'failed' && props.call.error}>
            <p class={styles.meta}>{props.call.error}</p>
          </Show>
          <Show when={view() && mode() === 'general'}>
            <p class={styles.meta}>{subagentCount(view()!)}</p>
          </Show>
          <Show when={(view()?.steps ?? []).length > 0}>
            <ul class={styles.steps}>
              <For each={view()?.steps ?? []}>{(step) => <StepRow step={step} />}</For>
            </ul>
          </Show>
          <Show when={view()?.answer}>
            <button
              type="button"
              class={styles.answerToggle}
              aria-expanded={answerOpen()}
              onClick={() => setAnswerOpen((current) => !current)}
            >
              Answer
            </button>
          </Show>
          <Show when={answerOpen() && view()?.answer}>
            <pre class={styles.detail}>{view()?.answer}</pre>
          </Show>
        </div>
      </Show>
    </div>
  )
}

export function StepRow(props: { step: SubagentStepView }) {
  const summary = () => subagentStepSummary(props.step)
  const failed = () => props.step.status === 'denied' || props.step.status === 'failed'
  return (
    <li class={`${styles.step} ${failed() ? styles.rowFailed : ''}`}>
      <ToolIcon name={props.step.name} />
      <span class={styles.verb}>{summary().verb}</span>
      <SummaryLabel summary={summary()} />
      <Show when={props.step.status === 'running'}>
        <span class={styles.spinner} aria-label="Running" />
      </Show>
    </li>
  )
}

function SummaryLabel(props: { summary: ToolSummary }) {
  return (
    <Show when={props.summary.target || props.summary.range}>
      <Show when={props.summary.target}>
        <span class={styles.target}>{props.summary.target}</span>
      </Show>
      <Show when={props.summary.range}>
        <span class={styles.range}>{props.summary.range}</span>
      </Show>
    </Show>
  )
}

function StatusMark(props: { status: 'running' | 'failed' | null }) {
  return (
    <Show when={props.status === 'running'}>
      <span class={styles.spinner} aria-label="Running" />
    </Show>
  )
}

function fetchHost(url: string): string {
  try {
    return new URL(url).host || 'a page'
  } catch {
    return 'a page'
  }
}

function ToolIcon(props: { name: string }) {
  const icon = { class: styles.icon, size: 14, 'aria-hidden': true as const }
  if (props.name === 'retrieve') {
    return <BarsBottomLeft {...icon} />
  }
  if (props.name === 'shell') {
    return <CommandLine {...icon} />
  }
  if (props.name === 'skill') {
    return <BookOpen {...icon} />
  }
  if (props.name === 'grep' || props.name === 'find' || props.name === 'web_search') {
    return <MagnifyingGlass {...icon} />
  }
  return <Document {...icon} />
}

function ApprovalActions(props: {
  busy: boolean
  onDecide: (decision: 'approve' | 'reject') => void
}) {
  return (
    <div class={styles.actions}>
      <button
        type="button"
        class={styles.reject}
        disabled={props.busy}
        onClick={() => props.onDecide('reject')}
      >
        Reject
      </button>
      <button
        type="button"
        class={styles.approve}
        disabled={props.busy}
        onClick={() => props.onDecide('approve')}
      >
        Approve
      </button>
    </div>
  )
}

/**
 * Open a card's path at its first changed line: a markdown file in the in-app
 * preview, anything else in the editor. A failure shows on the card.
 */
async function openSelectedFile(
  sessionId: string | null,
  path: string,
  line: number | undefined,
  setOpenError: (message: string | null) => void
) {
  setOpenError(null)
  if (isMarkdownPath(path)) {
    showPreview({ path, sessionId, line })
    return
  }
  try {
    await openPath({ sessionId, path, line })
  } catch (err: unknown) {
    setOpenError(err instanceof Error ? err.message : 'Failed to open file')
  }
}

function EditDiff(props: {
  expansionKey: string
  preview: EditPreview
  actions?: JSX.Element
  onOpenPath: (path: string, line?: number) => void
  onPeekPath: (path: string) => void
  sessionId: string | null
  openError?: string | null
}) {
  const [open, setOpen] = createOpen(`${props.expansionKey}:diff`)
  const [menuOpen, setMenuOpen] = createSignal(false)
  const canExpand = () =>
    props.preview.lines.length > EDIT_VISIBLE_LINES || props.preview.hidden > 0
  const visible = () => {
    if (open()) {
      return props.preview.lines
    }
    const firstChange = props.preview.lines.findIndex((line) => line.kind !== 'context')
    const from = firstChange < 0 ? 0 : firstChange
    return props.preview.lines.slice(from, from + EDIT_VISIBLE_LINES)
  }
  return (
    <div class={styles.edit}>
      <div class={styles.editHead}>
        <div class={styles.editRow}>
          <button
            type="button"
            class={`${styles.editPath} ${styles.editPathOpen}`}
            title={
              isMarkdownPath(props.preview.path)
                ? `Preview ${props.preview.path}`
                : `${openLabel()}: ${props.preview.path}`
            }
            onClick={() => {
              const line = props.preview.lines.find((entry) => entry.kind !== 'context')
              props.onOpenPath(props.preview.path, line?.lineNo)
            }}
            onContextMenu={(event) => {
              event.preventDefault()
              setMenuOpen(true)
            }}
          >
            {props.preview.path}
          </button>
          <PathMenu
            target={{ sessionId: props.sessionId, path: props.preview.path }}
            label={props.preview.path}
            open={menuOpen()}
            onOpenChange={setMenuOpen}
            onPeek={
              isMarkdownPath(props.preview.path)
                ? undefined
                : () => props.onPeekPath(props.preview.path)
            }
            includeResolved={isMarkdownPath(props.preview.path)}
          />
          <button
            type="button"
            class={styles.editCounts}
            aria-expanded={canExpand() ? open() : undefined}
            disabled={!canExpand()}
            onClick={() => {
              if (canExpand()) {
                setOpen((current) => !current)
              }
            }}
          >
            <span class={styles.add}>+{props.preview.additions}</span>
            <span class={styles.del}>-{props.preview.deletions}</span>
          </button>
        </div>
        {props.actions}
      </div>
      <Show when={props.openError}>
        <p class={styles.editOpenError}>{props.openError}</p>
      </Show>
      <DiffView lines={visible()} hidden={open() ? props.preview.hidden : 0} />
    </div>
  )
}

function DiffView(props: { lines: DiffLine[]; hidden: number }) {
  return (
    <div class={styles.diff}>
      <For each={props.lines}>
        {(line) => (
          <div class={styles.diffLine} data-kind={line.kind}>
            <span class={styles.lineNo}>{line.lineNo}</span>
            <span class={styles.mark}>
              {line.kind === 'add' ? '+' : line.kind === 'del' ? '−' : ' '}
            </span>
            <span class={styles.diffText}>{line.text}</span>
          </div>
        )}
      </For>
      <Show when={props.hidden > 0}>
        <p class={styles.more}>{props.hidden} more lines</p>
      </Show>
    </div>
  )
}

function useCappedOutput(
  sessionId: () => string | null,
  originalId: () => string | null | undefined,
  fallback: () => string
): () => string {
  const [loaded, setLoaded] = createSignal<{ id: string; text: string } | null>(null)
  createEffect(() => {
    const session = sessionId()
    const id = originalId()
    if (!session || !id) {
      return
    }
    let cancelled = false
    void getToolOriginal(session, id)
      .then((body) => {
        if (cancelled) {
          return
        }
        const text =
          body.kind === 'mcp'
            ? body.text
            : [body.stdout, body.stderr].filter((part) => part.length > 0).join('\n')
        if (text.length > 0) {
          setLoaded({ id, text })
        }
      })
      .catch(() => {})
    onCleanup(() => {
      cancelled = true
    })
  })
  return () => {
    const current = loaded()
    const id = originalId()
    if (current && id && current.id === id) {
      return current.text
    }
    return fallback()
  }
}

function ShellCard(props: {
  expansionKey: string
  summary: { verb: string; target: string }
  command: string
  output: string
  originalId?: string | null
  /** Why the approval card asks, beyond the command. Shown only while it waits. */
  reason?: string | null
  actions?: JSX.Element
  status?: JSX.Element
  defaultOpen?: boolean
  running?: boolean
  /** The live tail lost its start: there is more output than it holds. */
  cut?: boolean
}) {
  const shown = useCappedOutput(
    () => chat.activeSessionId,
    () => props.originalId,
    () => props.output
  )
  /**
   * A running command stays closed: the preview follows the tail of its output
   * live. Only a click writes to `expandedToolCalls`, and it outlives the card.
   */
  const chosen = () => expandedToolCalls.get(props.expansionKey)
  const [open, setOpenState] = createSignal(chosen() ?? props.defaultOpen ?? false)
  const setOpen = (value: boolean) => {
    expandedToolCalls.set(props.expansionKey, value)
    setOpenState(value)
  }
  return (
    <Show
      when={open()}
      fallback={
        <div class={styles.shell}>
          <div class={styles.editHead}>
            <button
              type="button"
              class={styles.editRow}
              aria-expanded={false}
              onClick={() => setOpen(true)}
            >
              <ToolIcon name="shell" />
              <span class={styles.verb}>{props.summary.verb}</span>
              <SummaryLabel summary={props.summary} />
              {props.status}
            </button>
            {props.actions}
          </div>
          <ApprovalReason text={props.reason} />
          <ShellPreview
            command={props.command}
            output={props.output}
            cut={props.cut ?? false}
            running={props.running ?? false}
          />
        </div>
      }
    >
      <div class={styles.shell}>
        <div class={styles.editHead}>
          <button
            type="button"
            class={styles.editRow}
            aria-expanded={true}
            onClick={() => setOpen(false)}
          >
            <ToolIcon name="shell" />
            <span class={styles.verb}>{props.summary.verb}</span>
            <SummaryLabel summary={props.summary} />
            {props.status}
          </button>
          {props.actions}
        </div>
        <ApprovalReason text={props.reason} />
        <ShellBody command={props.command} output={shown()} running={props.running ?? false} />
      </div>
    </Show>
  )
}

/** The tool's own reason for asking, such as the files a `[files]` table opens. */
function ApprovalReason(props: { text?: string | null }) {
  return <Show when={props.text}>{(text) => <p class={styles.approvalReason}>{text()}</p>}</Show>
}

function McpCard(props: {
  expansionKey: string
  summary: { verb: string; target: string }
  args: string
  output: string
  originalId?: string | null
  actions?: JSX.Element
  status?: JSX.Element
  defaultOpen?: boolean
}) {
  const shown = useCappedOutput(
    () => chat.activeSessionId,
    () => props.originalId,
    () => props.output
  )
  const [open, setOpen] = createOpen(props.expansionKey, props.defaultOpen ?? false)
  return (
    <div class={open() ? styles.shell : styles.call}>
      <div class={styles.editHead}>
        <button
          type="button"
          class={open() ? styles.editRow : styles.row}
          aria-expanded={open()}
          onClick={() => setOpen((current) => !current)}
        >
          <span class={styles.verb}>{props.summary.verb}</span>
          <SummaryLabel summary={props.summary} />
          {props.status}
        </button>
        {props.actions}
      </div>
      <Show when={open()}>
        <pre class={styles.toolArgs}>{props.args}</pre>
        <Show when={shown()}>
          <pre class={styles.shellBody}>{shown()}</pre>
        </Show>
      </Show>
    </div>
  )
}

function RetrieveCard(props: {
  expansionKey: string
  summary: ToolSummary
  view: RetrieveView
  status?: JSX.Element
}) {
  const [open, setOpen] = createOpen(props.expansionKey)
  const facts = () => {
    const view = props.view
    const page =
      view.totalLines > 0
        ? `lines ${view.startLine}–${view.endLine || view.startLine} of ${view.totalLines}`
        : null
    return [
      view.stream === 'both' ? 'stdout and stderr' : view.stream,
      view.exitCode != null ? `exit ${view.exitCode}` : null,
      view.truncated ? 'truncated' : null,
      view.raw ? 'raw' : null,
      page,
      view.nextOffset != null ? `more from L${view.nextOffset}` : null
    ].filter((fact): fact is string => fact != null && fact.length > 0)
  }
  return (
    <div class={open() ? styles.shell : styles.call}>
      <button
        type="button"
        class={open() ? styles.editRow : styles.row}
        aria-expanded={open()}
        onClick={() => setOpen((current) => !current)}
      >
        <ToolIcon name="retrieve" />
        <span class={styles.verb}>{props.summary.verb}</span>
        <SummaryLabel summary={props.summary} />
        {props.status}
      </button>
      <Show when={open()}>
        <div class={styles.retrieve}>
          <p class={styles.retrieveMeta}>{facts().join(' · ')}</p>
          <Show when={props.view.stdout}>
            <LogLines text={props.view.stdout} startLine={props.view.startLine} />
          </Show>
          <Show when={props.view.stderr}>
            <p class={styles.retrieveStream}>stderr</p>
            <LogLines
              text={props.view.stderr}
              startLine={props.view.stream === 'stderr' ? props.view.startLine : 1}
            />
          </Show>
          <Show when={!props.view.stdout && !props.view.stderr}>
            <p class={styles.retrieveMeta}>Empty page</p>
          </Show>
        </div>
      </Show>
    </div>
  )
}

function LogLines(props: { text: string; startLine: number }) {
  const lines = () => props.text.split('\n')
  return (
    <div class={styles.retrieveLog}>
      <For each={lines()}>
        {(line, index) => (
          <span class={line.startsWith('<<<ROBI_') ? styles.markerLine : styles.codeLine}>
            <span class={styles.lineNo}>{props.startLine + index()}</span>
            <span>{line}</span>
          </span>
        )}
      </For>
    </div>
  )
}

/**
 * Opened shell card: the whole command on the card's fill, then the output, which
 * scrolls. While the command runs, the output stays scrolled to its end unless the
 * user has scrolled up to read.
 */
function ShellBody(props: { command: string; output: string; running: boolean }) {
  let body: HTMLPreElement | undefined
  let following = true
  createEffect(
    on(
      () => props.output,
      () => {
        if (body && props.running && following) {
          body.scrollTop = body.scrollHeight
        }
      }
    )
  )
  return (
    <>
      <pre class={styles.shellCommand}>
        <span class={styles.prompt}>$</span> <ShellCommandText command={props.command} />
      </pre>
      <Show when={props.output}>
        <pre
          ref={body}
          class={`${styles.shellBody} ${styles.shellCardBody}`}
          onScroll={(event) => {
            const el = event.currentTarget
            following = el.scrollHeight - el.scrollTop - el.clientHeight < 4
          }}
        >
          {props.output}
        </pre>
      </Show>
      <Show when={props.running}>
        <OutputPending after={Boolean(props.output)} />
      </Show>
    </>
  )
}

/**
 * A shell command, syntax colored once the lazy highlighter has loaded. Until then,
 * or when the command stays plain, it is the text itself, so nothing shifts.
 */
function ShellCommandText(props: { command: string }) {
  const [tokens, setTokens] = createSignal<ShellToken[][] | undefined>(
    cachedShellTokens(props.command)
  )
  createEffect(
    on(
      () => props.command,
      (command) => {
        const hit = cachedShellTokens(command)
        setTokens(hit)
        if (hit) {
          return
        }
        let live = true
        onCleanup(() => {
          live = false
        })
        void highlightShell(command).then((lines) => {
          if (live && lines) {
            setTokens(lines)
          }
        })
      }
    )
  )
  return (
    <Show when={tokens()} fallback={props.command}>
      {(lines) => (
        <For each={lines()}>
          {(line, index) => (
            <>
              {index() > 0 ? '\n' : ''}
              <For each={line}>
                {(token) => (
                  <Show when={token.color} fallback={token.content}>
                    {(color) => <span style={{ color: color() }}>{token.content}</span>}
                  </Show>
                )}
              </For>
            </>
          )}
        </For>
      )}
    </Show>
  )
}

/** The output region of a call still running: three pulsing dots under any output so far. */
function OutputPending(props: { after: boolean }) {
  return (
    <div
      class={`${styles.outputPending} ${props.after ? styles.outputPendingAfter : ''}`}
      role="status"
      aria-label="Running"
    >
      <span class={styles.pendingDot} />
      <span class={styles.pendingDot} />
      <span class={styles.pendingDot} />
    </div>
  )
}

/**
 * Collapsed shell card: the command on one line, then the tail of the output. The
 * tail follows a running command. A fade at the top says there is more above it,
 * which opening the card shows.
 */
function ShellPreview(props: { command: string; output: string; cut: boolean; running: boolean }) {
  const lines = () => shellOutputTail(props.output, SHELL_PREVIEW_LINES + 1)
  const more = () => props.cut || lines().length > SHELL_PREVIEW_LINES
  const shown = () => lines().slice(-SHELL_PREVIEW_LINES)
  return (
    <>
      <pre class={`${styles.shellCommand} ${styles.shellPreviewCommand}`}>
        <span class={styles.prompt}>$</span> <ShellCommandText command={props.command} />
      </pre>
      <Show when={shown().length > 0}>
        <pre
          class={`${styles.shellPreview} ${more() ? styles.shellPreviewMore : ''}`}
          data-more={more() ? 'true' : undefined}
        >
          {shown().join('\n')}
        </pre>
      </Show>
      <Show when={props.running}>
        <OutputPending after={shown().length > 0} />
      </Show>
    </>
  )
}

function Detail(props: { detail: NonNullable<ReturnType<typeof toolDetail>>; panel?: boolean }) {
  const body = () => (props.panel ? styles.shellBody : styles.detail)
  return (
    <Show
      when={props.detail.kind !== 'error'}
      fallback={
        <pre class={props.panel ? `${styles.shellBody} ${styles.errorText}` : styles.error}>
          {props.detail.kind === 'error' ? props.detail.text : ''}
        </pre>
      }
    >
      <Show
        when={props.detail.kind === 'code'}
        fallback={
          <pre class={body()}>
            <For each={props.detail.kind === 'lines' ? props.detail.lines : []}>
              {(line) => <span class={styles.plainLine}>{line}</span>}
            </For>
          </pre>
        }
      >
        <pre class={body()}>
          <For each={props.detail.kind === 'code' ? props.detail.lines : []}>
            {(line, index) => (
              <span class={styles.codeLine}>
                <span class={styles.lineNo}>
                  {(props.detail.kind === 'code' ? props.detail.startLine : 1) + index()}
                </span>
                <span>{line}</span>
              </span>
            )}
          </For>
        </pre>
      </Show>
    </Show>
  )
}
