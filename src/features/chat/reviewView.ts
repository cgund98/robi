/**
 * A `delegate` review's result as the report card reads it. The result is
 * written by `agent/tools/delegate.rs::review` and checked there; this reads it
 * defensively anyway, because a stored transcript outlives the code.
 */

import { subagentView, type ChatToolCall, type SubagentStepView } from './toolCallView'

export type Severity = 'critical' | 'major' | 'minor'

export type ReviewFinding = {
  severity: Severity
  title: string
  file: string
  line?: number
  detail: string
  suggestion: string
}

export type ReviewView = {
  complete: boolean
  /** The reviewer's summary, or its last words when it did not finish. */
  summary: string
  base: string
  files: number
  added: number
  removed: number
  findings: ReviewFinding[]
  instructions: 'base' | 'working_tree' | 'none'
  warnings: string[]
  denied: string[]
  steps: SubagentStepView[]
}

const SEVERITIES: Severity[] = ['critical', 'major', 'minor']

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null
}

const text = (value: unknown) => (typeof value === 'string' ? value : '')
const count = (value: unknown) => (typeof value === 'number' ? value : 0)
const lines = (value: unknown) =>
  Array.isArray(value) ? value.filter((line): line is string => typeof line === 'string') : []

function finding(value: unknown): ReviewFinding | null {
  const item = record(value)
  const severity = SEVERITIES.find((known) => known === item?.severity)
  if (!item || !severity || !text(item.title) || !text(item.file)) {
    return null
  }
  return {
    severity,
    title: text(item.title),
    file: text(item.file),
    line: typeof item.line === 'number' ? item.line : undefined,
    detail: text(item.detail),
    suggestion: text(item.suggestion)
  }
}

/** Whether a `delegate` call asked for a review, finished or not. */
export function isReviewCall(call: ChatToolCall): boolean {
  return (
    call.name === 'delegate' &&
    (call.subagent?.mode === 'review' || record(call.args)?.mode === 'review')
  )
}

/**
 * The finished report, or null for anything else: a running or failed review,
 * a refusal such as `nothing_to_review`, or a result in another shape. One bad
 * finding makes the whole result null, so a report never drops one silently.
 */
export function reviewView(call: ChatToolCall): ReviewView | null {
  const result = record(call.result)
  if (!isReviewCall(call) || call.execution_status !== 'succeeded' || result?.mode !== 'review') {
    return null
  }
  if (
    (result.status !== 'complete' && result.status !== 'incomplete') ||
    !Array.isArray(result.findings)
  ) {
    return null
  }
  const findings = result.findings.map(finding)
  if (findings.some((item) => item === null)) {
    return null
  }
  const target = record(result.target)
  const source = result.instructions_source
  return {
    complete: result.status === 'complete',
    summary: text(result.answer),
    base: text(target?.base),
    files: count(target?.files),
    added: count(target?.added),
    removed: count(target?.removed),
    findings: findings as ReviewFinding[],
    instructions: source === 'base' || source === 'working_tree' ? source : 'none',
    warnings: lines(result.warnings),
    denied: lines(result.denied),
    steps: subagentView(call)?.steps ?? []
  }
}

/** Why a review did not run, such as no changes: a line for the row. */
export function reviewRefusal(call: ChatToolCall): string {
  const result = record(call.result)
  return isReviewCall(call) && text(result?.error) ? text(result?.message) : ''
}

/** `1 critical, 2 minor`, worst first. Empty when there are no findings. */
export function severityCounts(findings: ReviewFinding[]): string {
  return SEVERITIES.map((severity) => ({
    severity,
    total: findings.filter((item) => item.severity === severity).length
  }))
    .filter((item) => item.total > 0)
    .map((item) => `${item.total} ${item.severity}`)
    .join(', ')
}

/** What was compared, how much was read, and whose instructions applied. */
export function reviewFacts(view: ReviewView): string {
  const commands = view.steps.length
  const parts = [
    `${view.files} ${view.files === 1 ? 'file' : 'files'}, +${view.added} −${view.removed}`,
    `${commands} ${commands === 1 ? 'command' : 'commands'}`
  ]
  if (view.instructions !== 'none') {
    parts.push(
      view.instructions === 'base'
        ? '.pr_agent.toml from the base commit'
        : '.pr_agent.toml from the working tree'
    )
  }
  return parts.join(' · ')
}
