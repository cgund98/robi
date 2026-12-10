import type { SandboxChoice } from '../../api/sessions'

/**
 * Whether this sandbox needs the chat's own worktree.
 *
 * MicroVM boots a machine, and the harness refuses a session in the main
 * checkout: sharing it would expose `.git` and every other session's tree. So the
 * two go together, and the UI does not offer one without the other.
 */
export function sandboxNeedsWorktree(choice: SandboxChoice): boolean {
  return choice === 'microvm'
}

/**
 * Why the greeting's Send is disabled, or null when this draft can be sent.
 *
 * Both branches are states the server would refuse or answer badly: a worktree
 * session the workspace cannot make, and a VM with no tree to work in.
 */
export function draftBlockedReason(args: {
  choice: SandboxChoice
  worktree: boolean
  worktreesEnabled: boolean
}): string | null {
  if (!sandboxNeedsWorktree(args.choice)) {
    return null
  }
  if (!args.worktreesEnabled) {
    return 'MicroVM needs its own worktree, and this workspace has none. Add a [worktrees] table to .robi/sandbox.toml, or choose another sandbox.'
  }
  if (!args.worktree) {
    return 'MicroVM needs its own worktree. Turn on the worktree switch to send this chat.'
  }
  return null
}
