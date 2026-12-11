/**
 * Reading back the message the feedback panel sends (built by
 * `agent/worktree/feedback.rs::instruction`), so the transcript can draw it as
 * cards instead of raw tags. Anything that does not parse stays plain text.
 */

export type FeedbackEntry = {
  attrs: Record<string, string>
  /** The diff hunk the comment sits on. */
  hunk: string | null
  /** The reviewer's or CI's text, as written. */
  body: string
  /** The end of a check's job log. */
  log: string | null
  /** A check's page, when its log was not read. */
  details: string | null
}

export type FeedbackMessage = {
  number: number
  title: string
  /** The framing the agent was given, before the first item. */
  preamble: string
  entries: FeedbackEntry[]
}

const HEAD = /^Review feedback on pull request #(\d+) \((.*)\)\./
const TAG = /<feedback((?:\s+[a-z_]+="[^"]*")*)>\n([\s\S]*?)<\/feedback>/g
const ATTR = /([a-z_]+)="([^"]*)"/g
const HUNK = /^````diff\n([\s\S]*?)\n````\n/
const LOG =
  /\nLog excerpt:\n````text\n([\s\S]*?)\n````\n?$|^Log excerpt:\n````text\n([\s\S]*?)\n````\n?$/
const DETAILS = /(?:^|\n)Details: (\S+)\n?$/

/** Undo the quoting robi applied: escaped quotes and broken closing tags. */
function unquote(text: string): string {
  return text.replace(/<\\\/feedback/g, '</feedback')
}

function parseEntry(attrText: string, inner: string): FeedbackEntry {
  const attrs: Record<string, string> = {}
  for (const [, key, value] of attrText.matchAll(ATTR)) {
    attrs[key!] = value!.replace(/&quot;/g, '"')
  }
  let rest = inner
  let hunk: string | null = null
  const hunkMatch = HUNK.exec(rest)
  if (hunkMatch) {
    hunk = unquote(hunkMatch[1]!)
    rest = rest.slice(hunkMatch[0].length)
  }
  let log: string | null = null
  const logMatch = LOG.exec(rest)
  if (logMatch) {
    log = unquote(logMatch[1] ?? logMatch[2]!)
    rest = rest.slice(0, logMatch.index)
  }
  let details: string | null = null
  const detailsMatch = DETAILS.exec(rest)
  if (detailsMatch) {
    details = detailsMatch[1]!
    rest = rest.slice(0, detailsMatch.index)
  }
  return { attrs, hunk, body: unquote(rest.trim()), log, details }
}

/** The feedback message's parts, or null for any other message. */
export function parseFeedbackMessage(content: string): FeedbackMessage | null {
  const head = HEAD.exec(content)
  if (!head) {
    return null
  }
  const first = content.indexOf('\n<feedback ')
  if (first < 0) {
    return null
  }
  const entries: FeedbackEntry[] = []
  for (const match of content.matchAll(TAG)) {
    entries.push(parseEntry(match[1] ?? '', match[2] ?? ''))
  }
  if (entries.length === 0) {
    return null
  }
  return {
    number: Number(head[1]),
    title: head[2]!,
    preamble: content.slice(0, first).trim(),
    entries
  }
}

const KIND: Record<string, string> = {
  review_thread: 'Review comment',
  comment: 'Comment',
  review: 'Review',
  check: 'Check'
}

/** What kind of item, in words. */
export function kindLabel(entry: FeedbackEntry): string {
  return KIND[entry.attrs.kind ?? ''] ?? 'Feedback'
}

/** Where it points: `path:lines`, a check's name and status, or nothing. */
export function placeLabel(entry: FeedbackEntry): string {
  const { path, lines, line, name, status } = entry.attrs
  if (name) {
    return status ? `${name} · ${status.replace('_', ' ')}` : name
  }
  if (path) {
    const at = lines ?? line
    return at ? `${path}:${at}` : path
  }
  return ''
}

/** The body's first line, for the collapsed row. */
export function firstLine(entry: FeedbackEntry): string {
  return (
    entry.body
      .split('\n')
      .find((line) => line.trim())
      ?.trim() ?? ''
  )
}
