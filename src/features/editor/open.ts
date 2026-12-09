import { openInEditor, revealPath } from '../../api/editors'
import { errors } from '../../state/errorLog'
import { workspaces } from '../../state/workspaceStore'

/** A path in the open workspace, resolved in the session's root. */
export type PathRef = {
  sessionId?: string | null
  /** Root-relative. Empty opens the root folder. */
  path?: string
  line?: number
}

function workspaceId(): string {
  const id = workspaces.activeWorkspaceId
  if (!id) {
    throw new Error('Open a workspace first.')
  }
  return id
}

/** Open `ref` in the resolved editor, or in `editor` when given. Throws the API's message. */
export async function openPath(ref: PathRef, editor?: string): Promise<void> {
  await openInEditor({ workspaceId: workspaceId(), ...ref, editor })
}

/** Show `ref` in the file manager. Throws the API's message. */
export async function revealInFileManager(ref: PathRef): Promise<void> {
  await revealPath({ workspaceId: workspaceId(), ...ref })
}

/** Run `action` and put a failure in the shell's error notices. */
export function reporting(action: () => Promise<void>, sessionId?: string | null): void {
  void action().catch((err: unknown) => {
    errors.report(err instanceof Error ? err.message : 'Failed to open', sessionId ?? null)
  })
}

/** "Reveal in Finder" on macOS, a generic label elsewhere. */
export function revealLabel(): string {
  return typeof navigator !== 'undefined' && /Mac/i.test(navigator.userAgent)
    ? 'Reveal in Finder'
    : 'Show in file manager'
}
