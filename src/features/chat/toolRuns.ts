import type { ChatMessage } from '../../api/messages'
import { reviewView } from './reviewView'
import { needsDecision, statusOf, type ChatToolCall } from './toolCallView'

type Phase = 'idle' | 'thinking' | 'responding'

/**
 * One row of a turn: an assistant reply's text, a run of tool calls with no
 * reply text between them, or a finished code review.
 */
export type TurnItem =
  | { kind: 'text'; id: string; message: ChatMessage }
  | { kind: 'run'; id: string; calls: ChatToolCall[]; folded: boolean }
  | { kind: 'review'; id: string; call: ChatToolCall }

/**
 * A turn's assistant messages as text and runs, in transcript order.
 *
 * A run folds once a reply with text follows it in the same turn, or once a user
 * message follows the turn (`followed`): the user interrupted before the model
 * replied. The run the agent is working on has neither after it, so it stays
 * open, and so does the last run of the newest turn when it ended without a
 * reply. A run that holds a call waiting on approval never folds.
 *
 * A finished review is its own row and never folds: its report is what the user
 * asked to read. The runs on either side of it fold as they would without it.
 */
export function turnItems(messages: ChatMessage[], phase: Phase, followed = false): TurnItem[] {
  const items: TurnItem[] = []
  let run: ChatToolCall[] = []
  /** Runs since the last reply text. They fold together. */
  let unfolded: Extract<TurnItem, { kind: 'run' }>[] = []
  const closeRun = () => {
    if (run.length === 0) {
      return
    }
    const item = { kind: 'run' as const, id: `run:${run[0]!.id}`, calls: run, folded: false }
    items.push(item)
    unfolded.push(item)
    run = []
  }
  const fold = () => {
    for (const item of unfolded) {
      item.folded = !item.calls.some((call) => needsDecision(call, phase))
    }
    unfolded = []
  }
  for (const message of messages) {
    if (message.role !== 'assistant') {
      continue
    }
    if (message.content.trim()) {
      closeRun()
      fold()
      items.push({ kind: 'text', id: message.id, message })
    }
    for (const call of message.tool_calls) {
      if (reviewView(call)) {
        closeRun()
        items.push({ kind: 'review', id: `review:${call.id}`, call })
      } else {
        run.push(call)
      }
    }
  }
  closeRun()
  if (followed) {
    fold()
  }
  return items
}

type Kind = { singular: string; plural: string }

const KINDS: Record<string, Kind> = {
  shell: { singular: 'ran 1 command', plural: 'ran N commands' },
  web_search: { singular: 'searched the web once', plural: 'searched the web N times' },
  web_fetch: { singular: 'fetched 1 page', plural: 'fetched N pages' },
  delegate: { singular: 'ran 1 agent', plural: 'ran N agents' },
  retrieve: { singular: 'retrieved 1 output', plural: 'retrieved N outputs' },
  grant: { singular: 'requested 1 grant', plural: 'requested N grants' },
  skill: { singular: 'loaded 1 skill', plural: 'loaded N skills' }
}

const OTHER: Kind = { singular: 'called 1 tool', plural: 'called N tools' }

export type RunLabel = {
  /** The counts by kind, such as `Ran 3 commands, fetched 1 page`. */
  text: string
  /** Calls the user refused. They never ran. */
  rejected: number
  /** Calls that ran and failed, were cancelled, or timed out. */
  failed: number
}

/** The one-line summary of a folded run. */
export function runLabel(calls: ChatToolCall[], phase: Phase): RunLabel {
  const counts = new Map<Kind, number>()
  let rejected = 0
  let failed = 0
  for (const call of calls) {
    const kind = KINDS[call.name] ?? OTHER
    counts.set(kind, (counts.get(kind) ?? 0) + 1)
    if (call.approval_status === 'rejected') {
      rejected += 1
    } else if (statusOf(call, phase) === 'failed') {
      failed += 1
    }
  }
  const text = [...counts]
    .map(([kind, count]) => (count === 1 ? kind.singular : kind.plural.replace('N', `${count}`)))
    .join(', ')
  return { text: text.charAt(0).toUpperCase() + text.slice(1), rejected, failed }
}
