import { createSignal } from 'solid-js'

import { resolvePaths, type PathKind } from '../../api/editors'

/** The most paths the API takes in one call. */
const BATCH = 200
/** How long links rendered together wait, so a reply is one request. */
const FLUSH_MS = 30
/** A missing path is asked about again after this long: the agent may create it. */
const MISSING_TTL_MS = 15_000

type Entry = { kind: PathKind; at: number }
type Scope = { workspaceId: string; sessionId: string | null; paths: Set<string> }

const cache = new Map<string, Entry>()
const queued = new Map<string, Scope>()
const inFlight = new Set<string>()
let timer: ReturnType<typeof setTimeout> | null = null
const [version, setVersion] = createSignal(0)

function scopeKey(workspaceId: string, sessionId: string | null): string {
  return `${workspaceId}|${sessionId ?? ''}`
}

function entryKey(scope: string, path: string): string {
  return `${scope}|${path}`
}

/**
 * What `path` names in the session's root, or undefined while it is being
 * asked. Reactive: a component that reads it renders again when the answer
 * lands. Links rendered within a few milliseconds of each other share one
 * request per session.
 */
export function pathKind(
  workspaceId: string,
  sessionId: string | null,
  path: string
): PathKind | undefined {
  version()
  const scope = scopeKey(workspaceId, sessionId)
  const key = entryKey(scope, path)
  const hit = cache.get(key)
  if (hit && (hit.kind !== 'missing' || Date.now() - hit.at < MISSING_TTL_MS)) {
    return hit.kind
  }
  if (!inFlight.has(key)) {
    enqueue(scope, workspaceId, sessionId, path)
  }
  return hit?.kind
}

function enqueue(scope: string, workspaceId: string, sessionId: string | null, path: string) {
  let entry = queued.get(scope)
  if (!entry) {
    entry = { workspaceId, sessionId, paths: new Set() }
    queued.set(scope, entry)
  }
  entry.paths.add(path)
  if (timer === null) {
    timer = setTimeout(flush, FLUSH_MS)
  }
}

function flush() {
  timer = null
  const scopes = [...queued.entries()]
  queued.clear()
  for (const [scope, entry] of scopes) {
    const paths = [...entry.paths]
    for (let start = 0; start < paths.length; start += BATCH) {
      void ask(scope, entry, paths.slice(start, start + BATCH))
    }
  }
}

async function ask(scope: string, entry: Scope, paths: string[]) {
  const keys = paths.map((path) => entryKey(scope, path))
  keys.forEach((key) => inFlight.add(key))
  let kinds: PathKind[]
  try {
    kinds = await resolvePaths(entry.workspaceId, entry.sessionId, paths)
  } catch {
    // An API that cannot answer leaves the paths as text until the TTL passes.
    kinds = paths.map(() => 'missing')
  }
  const at = Date.now()
  keys.forEach((key, index) => {
    inFlight.delete(key)
    cache.set(key, { kind: kinds[index] ?? 'missing', at })
  })
  setVersion((value) => value + 1)
}

/** Forget every answer. For tests. */
export function resetPathResolver(): void {
  cache.clear()
  queued.clear()
  inFlight.clear()
  if (timer !== null) {
    clearTimeout(timer)
    timer = null
  }
}
