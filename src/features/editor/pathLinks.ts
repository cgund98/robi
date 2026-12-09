/**
 * Find paths in a reply and mark them as links.
 *
 * `remarkPathLinks` walks `text` and `inlineCode` nodes. It skips code blocks,
 * existing links, and URLs. A candidate is a token that starts with `./`,
 * `../`, or `/`, or has a `/` between two name characters, or is a bare file
 * name with an extension (`Cargo.toml`). An optional `:12`, `:12:4`, `:12-20`,
 * or `#L12` suffix is the line. Trailing `.` is trimmed.
 *
 * A marked candidate is not yet a link: its href is `robi-path:`, and the link
 * component renders it as plain text unless the API says the path exists. That
 * check is what keeps `and/or` in a sentence from looking clickable.
 */

export const PATH_SCHEME = 'robi-path:'

export type PathCandidate = {
  /** The path as written, without the line suffix. */
  path: string
  /** The 1-based line from the suffix. */
  line?: number
}

const NAME = String.raw`[\w.@+-]`
/** Optional prefix, segments, last segment, optional trailing slash, then the line. */
const TOKEN = new RegExp(
  String.raw`(?<![\w/.~@+-])((?:\.{1,2}/|/)?(?:${NAME}+/)*${NAME}+/?)((?::\d+(?:[:-]\d+)?)|(?:#L\d+(?:-L?\d+)?))?`,
  'g'
)
const URL = /\b[a-z][a-z0-9+.-]*:\/\/\S+|\bwww\.\S+|\S+@\S+\.\w+/gi
const BARE_FILE = /^[\w@+-][\w.@+-]*\.[A-Za-z][A-Za-z0-9]{0,9}$/

/** True when `path` (no line suffix) looks like a path worth checking. */
export function isCandidate(path: string): boolean {
  if (path.length < 2 || path.length > 400) {
    return false
  }
  if (path.startsWith('./') || path.startsWith('../')) {
    return path.length > 2
  }
  if (path.startsWith('/')) {
    return /^\/[\w.@+-]+\/[\w.@+-]/.test(path)
  }
  if (/[\w@+-]\/[\w.@+-]/.test(path)) {
    return true
  }
  return BARE_FILE.test(path)
}

function lineOf(suffix: string | undefined): number | undefined {
  if (!suffix) {
    return undefined
  }
  const match = /\d+/.exec(suffix)
  const line = match ? Number(match[0]) : NaN
  return Number.isFinite(line) && line > 0 ? line : undefined
}

/** One piece of a split text: plain, or a candidate with the text it covers. */
export type Piece = { text: string; candidate?: PathCandidate }

/** Split `text` into plain runs and candidates. URLs and emails stay plain. */
export function splitPaths(text: string): Piece[] {
  const pieces: Piece[] = []
  let last = 0
  for (const url of text.matchAll(URL)) {
    scan(text.slice(last, url.index), pieces)
    pieces.push({ text: url[0] })
    last = url.index + url[0].length
  }
  scan(text.slice(last), pieces)
  return merge(pieces)
}

function scan(segment: string, pieces: Piece[]): void {
  let cursor = 0
  for (const match of segment.matchAll(TOKEN)) {
    let raw = match[1]
    const suffix = match[2]
    let covered = match[0]
    if (!suffix) {
      const trimmed = raw.replace(/\.+$/, '')
      covered = covered.slice(0, covered.length - (raw.length - trimmed.length))
      raw = trimmed
    }
    if (!isCandidate(raw)) {
      continue
    }
    if (match.index > cursor) {
      pieces.push({ text: segment.slice(cursor, match.index) })
    }
    pieces.push({ text: covered, candidate: { path: raw, line: lineOf(suffix) } })
    cursor = match.index + covered.length
  }
  if (cursor < segment.length) {
    pieces.push({ text: segment.slice(cursor) })
  }
}

function merge(pieces: Piece[]): Piece[] {
  const out: Piece[] = []
  for (const piece of pieces) {
    const prev = out[out.length - 1]
    if (prev && !prev.candidate && !piece.candidate) {
      prev.text += piece.text
    } else if (piece.text) {
      out.push({ ...piece })
    }
  }
  return out
}

/** The whole of an inline code span, when it is one path. */
export function codeCandidate(value: string): PathCandidate | null {
  const trimmed = value.trim()
  const pieces = splitPaths(trimmed)
  if (pieces.length === 1 && pieces[0].candidate && pieces[0].text === trimmed) {
    return pieces[0].candidate
  }
  return null
}

export function encodeHref(candidate: PathCandidate): string {
  const line = candidate.line ? `#L${candidate.line}` : ''
  return `${PATH_SCHEME}${encodeURIComponent(candidate.path)}${line}`
}

/** The candidate a `robi-path:` href carries, or null for any other href. */
export function decodeHref(href: string | undefined): PathCandidate | null {
  if (!href || !href.startsWith(PATH_SCHEME)) {
    return null
  }
  const rest = href.slice(PATH_SCHEME.length)
  const [encoded, fragment] = rest.split('#')
  let path: string
  try {
    path = decodeURIComponent(encoded)
  } catch {
    return null
  }
  const line = fragment ? lineOf(fragment) : undefined
  return line ? { path, line } : { path }
}

/** A relative markdown link, as a candidate. A `.md` target opens in the preview. */
export function relativeLinkCandidate(href: string | undefined): PathCandidate | null {
  if (!href) {
    return null
  }
  const trimmed = href.trim()
  if (!trimmed || trimmed.startsWith('#') || /^[a-z][a-z0-9+.-]*:/i.test(trimmed)) {
    return null
  }
  let decoded: string
  try {
    decoded = decodeURI(trimmed)
  } catch {
    return null
  }
  const [path, fragment] = decoded.split('#')
  if (!path) {
    return null
  }
  const line = fragment ? lineOf(fragment) : undefined
  return line ? { path, line } : { path }
}

type MdNode = {
  type: string
  value?: string
  url?: string
  children?: MdNode[]
}

/** Node types whose text is never scanned. */
const SKIP = new Set(['link', 'linkReference', 'code', 'html', 'definition', 'image'])

function linkNode(candidate: PathCandidate, child: MdNode): MdNode {
  return { type: 'link', url: encodeHref(candidate), children: [child] }
}

function transform(node: MdNode): void {
  if (!node.children || SKIP.has(node.type)) {
    return
  }
  const next: MdNode[] = []
  for (const child of node.children) {
    if (child.type === 'text' && child.value) {
      for (const piece of splitPaths(child.value)) {
        next.push(
          piece.candidate
            ? linkNode(piece.candidate, { type: 'text', value: piece.text })
            : { type: 'text', value: piece.text }
        )
      }
      continue
    }
    if (child.type === 'inlineCode' && child.value) {
      const candidate = codeCandidate(child.value)
      next.push(candidate ? linkNode(candidate, child) : child)
      continue
    }
    transform(child)
    next.push(child)
  }
  node.children = next
}

/** The remark plugin. */
export function remarkPathLinks() {
  return (tree: MdNode) => {
    transform(tree)
  }
}
