import {
  createEffect,
  createResource,
  createSignal,
  Match,
  onCleanup,
  Show,
  Switch
} from 'solid-js'

import type { Worktree } from '../../api/sessions'
import {
  abortMerge,
  askAgentToMerge,
  continueMerge,
  previewMerge,
  takeMergeSide,
  type MergeAsk,
  type MergeSide,
  type MergeStatus
} from '../../api/worktrees'
import { worktrees } from '../../state/worktreeStore'
import { ConflictPanel, type ConflictAction } from '../worktrees/ConflictPanel'
import { plural } from '../worktrees/worktreeText'
import { announceSync } from '../../state/statusNotes'
import styles from './WorktreeStatus.module.css'

export type MergeCardProps = {
  sessionId: string
  worktree: Worktree
  /** Called after an action lands, so the session row is read again. */
  onChanged: (sessionId: string) => void
}

function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback
}

/**
 * A merge that stopped in the session's tree: a conflict, a failed check, a
 * main checkout that blocks landing, or an integrated merge waiting to land.
 * Shown above the composer while the row's `merge_target` is set, and after
 * it lands until dismissed.
 */
export function MergeCard(props: MergeCardProps) {
  const target = () => props.worktree.merge_target ?? null
  const landed = () => worktrees.landed[props.sessionId] ?? null
  /** A **Sync with base** stops the same way; only the words differ. */
  const sync = () => props.worktree.merge_sync

  const [status, { mutate, refetch }] = createResource(
    () =>
      target()
        ? {
            target: target()!,
            tick: worktrees.ticks[props.sessionId] ?? 0,
            message: props.worktree.message ?? ''
          }
        : null,
    async (key): Promise<MergeStatus | null> => {
      try {
        const preview = await previewMerge(props.sessionId, { target: key.target })
        return preview.merge
      } catch {
        return null
      }
    }
  )
  const [pending, setPending] = createSignal<ConflictAction | null>(null)
  const busy = () => pending() !== null
  const [error, setError] = createSignal<string | null>(null)
  const [asked, setAsked] = createSignal(false)
  const [copied, setCopied] = createSignal<string | null>(null)

  const current = () => (target() ? (status.latest ?? null) : null)
  const conflicted = () => {
    const merge = current()
    return merge?.status === 'conflicted' ? merge : null
  }
  // The branch chip marks a conflict from the store, and the panel follows it.
  createEffect(() => {
    // Nothing read yet for this merge: keep what the action that started it
    // recorded, so a panel it opened stays open.
    if (status.loading || (target() && !status.latest)) {
      return
    }
    worktrees.noteMergeStatus(props.sessionId, current(), false)
  })
  onCleanup(() => worktrees.noteMergeStatus(props.sessionId, null, false))
  const panelOpen = () => worktrees.conflictSessionId === props.sessionId

  const run = async (
    action: () => Promise<MergeStatus>,
    fallback: string,
    what: ConflictAction
  ) => {
    setPending(what)
    setError(null)
    try {
      const next = await action()
      if (next.status === 'merged') {
        worktrees.noteLanded(props.sessionId, next)
      }
      announceSync(next)
      mutate(next)
      setAsked(false)
      props.onChanged(props.sessionId)
    } catch (err) {
      setError(errorText(err, fallback))
      void refetch()
    } finally {
      setPending(null)
    }
  }

  const ask = async (kind: MergeAsk) => {
    setPending({ kind: 'ask' })
    setError(null)
    try {
      await askAgentToMerge(props.sessionId, kind)
      setAsked(true)
      props.onChanged(props.sessionId)
    } catch (err) {
      setError(errorText(err, 'The message to the agent was refused'))
    } finally {
      setPending(null)
    }
  }

  const side = (path: string, which: MergeSide) =>
    run(() => takeMergeSide(props.sessionId, path, which), 'Could not keep that version', {
      kind: 'side',
      path,
      side: which
    })
  // One side for every conflicting file, a file at a time; the last answer is
  // the status.
  const allSides = (which: MergeSide) =>
    run(
      async () => {
        let next = conflicted()!
        for (const path of [...next.files]) {
          next = await takeMergeSide(props.sessionId, path, which)
          mutate(next)
          if (next.status !== 'conflicted') {
            break
          }
        }
        return next
      },
      'Could not keep that version',
      { kind: 'all', side: which }
    )
  const proceed = (landAnyway = false) =>
    run(() => continueMerge(props.sessionId, landAnyway), 'The merge could not continue', {
      kind: 'continue'
    })
  const abort = () =>
    run(() => abortMerge(props.sessionId), 'The merge could not be aborted', { kind: 'abort' })

  const copy = (key: string, text: string) => {
    void navigator.clipboard.writeText(text).then(() => {
      setCopied(key)
      setTimeout(() => setCopied((value) => (value === key ? null : value)), 1500)
    })
  }

  const rebaseStep = () => {
    const merge = current()
    return merge?.rebase_step && merge.rebase_total
      ? ` · commit ${merge.rebase_step} of ${merge.rebase_total}`
      : ''
  }

  const Errors = () => (
    <Show when={error()}>
      <p class={styles.error} role="alert">
        {error()}
      </p>
    </Show>
  )

  const AskedNote = () => (
    <Show when={asked()}>
      <p class={styles.note} data-testid="merge-asked">
        Sent to the agent. When its turn ends, click <strong>Continue</strong>.
      </p>
    </Show>
  )

  return (
    <Switch>
      <Match when={conflicted()}>
        {(merge) => (
          <section class={styles.card} data-testid="merge-conflict">
            <h3 class={styles.titleWarn}>
              {sync() ? 'Sync conflict' : 'Merge conflict'}
              {rebaseStep()}
            </h3>
            <p class={styles.lede}>
              {plural(merge().files.length, 'file conflicts', 'files conflict')}{' '}
              {sync() ? (
                <>
                  rebasing onto <code>{target()}</code>.
                </>
              ) : (
                <>
                  merging into <code>{target()}</code>.
                </>
              )}{' '}
              Nothing in the main checkout changed.
            </p>
            <AskedNote />
            <Errors />
            <div class={styles.actions}>
              <button
                type="button"
                class={styles.secondary}
                disabled={busy()}
                onClick={() => void abort()}
              >
                Abort
              </button>
              <button
                type="button"
                class={styles.secondary}
                disabled={busy()}
                onClick={() => void proceed()}
              >
                Continue
              </button>
              <button
                type="button"
                class={styles.primary}
                onClick={() => worktrees.openConflicts(props.sessionId)}
                data-testid="merge-solve"
              >
                Solve conflict…
              </button>
            </div>
            <Show when={panelOpen()}>
              <ConflictPanel
                sessionId={props.sessionId}
                worktree={props.worktree}
                target={target() ?? ''}
                sync={sync()}
                merge={merge()}
                pending={pending()}
                error={error()}
                asked={asked()}
                onSide={(path, which) => void side(path, which)}
                onAllSides={(which) => void allSides(which)}
                onContinue={() => void proceed()}
                onAbort={() => void abort()}
                onAsk={() => void ask('resolve')}
                onClose={() => worktrees.closeConflicts()}
              />
            </Show>
          </section>
        )}
      </Match>
      <Match when={current()?.status === 'check_failed' && current()}>
        {(merge) => (
          <section class={styles.card} data-testid="merge-check-failed">
            <h3 class={styles.titleDanger}>Merge check failed</h3>
            <p class={styles.lede}>
              <code>[worktrees.merge] check</code> failed before landing on <code>{target()}</code>.
            </p>
            <Show when={merge().message}>
              {(message) => <pre class={styles.output}>{message()}</pre>}
            </Show>
            <AskedNote />
            <Errors />
            <div class={styles.actions}>
              <button
                type="button"
                class={styles.secondary}
                disabled={busy()}
                onClick={() => void abort()}
              >
                Abort
              </button>
              <button
                type="button"
                class={styles.secondary}
                disabled={busy()}
                onClick={() => void proceed(true)}
              >
                Land anyway
              </button>
              <button
                type="button"
                class={styles.secondary}
                disabled={busy()}
                onClick={() => void proceed()}
              >
                Continue
              </button>
              <button
                type="button"
                class={styles.primary}
                disabled={busy()}
                onClick={() => void ask('fix')}
              >
                Ask the agent to fix
              </button>
            </div>
          </section>
        )}
      </Match>
      <Match when={current()?.status === 'host_blocked' && current()}>
        {(merge) => (
          <section class={styles.card} data-testid="merge-host-blocked">
            <h3 class={styles.titleWarn}>The main checkout blocks the merge</h3>
            <Show when={merge().message}>
              {(message) => <p class={styles.lede}>{message()}</p>}
            </Show>
            <Show when={merge().files.length > 0}>
              <pre class={styles.output}>{merge().files.join('\n')}</pre>
            </Show>
            <p class={styles.note}>
              Commit or stash those files in the main checkout, then continue.
            </p>
            <Errors />
            <div class={styles.actions}>
              <button
                type="button"
                class={styles.secondary}
                disabled={busy()}
                onClick={() => void abort()}
              >
                Abort
              </button>
              <button
                type="button"
                class={styles.primary}
                disabled={busy()}
                onClick={() => void proceed()}
              >
                Continue
              </button>
            </div>
          </section>
        )}
      </Match>
      <Match when={current()?.status === 'integrated'}>
        <section class={styles.card} data-testid="merge-integrated">
          <h3 class={styles.titleWarn}>Ready to land on {target()}</h3>
          <p class={styles.lede}>
            The worktree has <code>{target()}</code> merged in. Continue lands it.
          </p>
          <Errors />
          <div class={styles.actions}>
            <button
              type="button"
              class={styles.secondary}
              disabled={busy()}
              onClick={() => void abort()}
            >
              Abort
            </button>
            <button
              type="button"
              class={styles.primary}
              disabled={busy()}
              onClick={() => void proceed()}
            >
              Continue
            </button>
          </div>
        </section>
      </Match>
      <Match when={!target() && landed()}>
        {(merge) => (
          <section class={styles.card} data-testid="merge-landed">
            <h3 class={styles.titleSuccess}>
              Merged into {merge().target} at {(merge().commit ?? '').slice(0, 7)}
            </h3>
            <Show when={merge().push_command}>
              {(command) => (
                <p class={styles.note}>
                  Robi does not push. To publish the branch: <code>{command()}</code>{' '}
                  <button type="button" class={styles.link} onClick={() => copy('push', command())}>
                    {copied() === 'push' ? 'Copied' : 'Copy'}
                  </button>
                </p>
              )}
            </Show>
            <div class={styles.actions}>
              <button
                type="button"
                class={styles.secondary}
                onClick={() => worktrees.noteLanded(props.sessionId, null)}
              >
                Dismiss
              </button>
            </div>
          </section>
        )}
      </Match>
      <Match when={error()}>
        <Errors />
      </Match>
    </Switch>
  )
}
