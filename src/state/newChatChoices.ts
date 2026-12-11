import type { SandboxChoice } from '../api/sessions'

/**
 * The new-chat sandbox and worktree switch as last set for one workspace, on
 * this machine. The branch name is not here: a branch belongs to one chat.
 */
export type NewChatChoices = {
  worktree: boolean
  sandbox: SandboxChoice
}

const DEFAULTS: NewChatChoices = { worktree: false, sandbox: 'default' }

const SANDBOX_CHOICES: readonly SandboxChoice[] = ['default', 'os', 'container', 'microvm']

function storageKey(workspaceId: string): string {
  return `robi.newChat.${workspaceId}`
}

function isSandboxChoice(value: unknown): value is SandboxChoice {
  return typeof value === 'string' && (SANDBOX_CHOICES as readonly string[]).includes(value)
}

/**
 * The remembered choices for `workspaceId`, or the defaults: the workspace root
 * and the Default sandbox. A stored MicroVM brings the worktree with it, since
 * it cannot run without one.
 */
export function readNewChatChoices(workspaceId: string | null): NewChatChoices {
  if (!workspaceId) {
    return { ...DEFAULTS }
  }
  let raw: string | null
  try {
    raw = localStorage.getItem(storageKey(workspaceId))
  } catch {
    return { ...DEFAULTS }
  }
  if (!raw) {
    return { ...DEFAULTS }
  }
  let parsed: unknown
  try {
    parsed = JSON.parse(raw)
  } catch {
    return { ...DEFAULTS }
  }
  if (typeof parsed !== 'object' || parsed === null) {
    return { ...DEFAULTS }
  }
  const record = parsed as Record<string, unknown>
  const sandbox = isSandboxChoice(record.sandbox) ? record.sandbox : DEFAULTS.sandbox
  const worktree = record.worktree === true || sandbox === 'microvm'
  return { worktree, sandbox }
}

/** Merges `patch` into the workspace's remembered choices. No workspace, no write. */
export function writeNewChatChoices(
  workspaceId: string | null,
  patch: Partial<NewChatChoices>
): void {
  if (!workspaceId) {
    return
  }
  const next = { ...readNewChatChoices(workspaceId), ...patch }
  try {
    localStorage.setItem(storageKey(workspaceId), JSON.stringify(next))
  } catch {
    // A blocked storage backend only costs the remembered choice.
  }
}
