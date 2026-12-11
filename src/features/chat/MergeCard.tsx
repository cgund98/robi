import { createResource, createSignal, For, Match, Show, Switch } from 'solid-js'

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
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)
  const [asked, setAsked] = createSignal(false)
  const [copied, setCopied] = createSignal<string | null>(null)

  const current = () => (target() ? (status.latest ?? null) : null)

  const run = async (action: () => Promise<MergeStatus>, fallback: string) => {
    setBusy(true)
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
      setBusy(false)
    }
  }

  const ask = async (kind: MergeAsk) => {
    setBusy(true)
    setError(null)
    try {
      await askAgentToMerge(props.sessionId, kind)
      setAsked(true)
      props.onChanged(props.sessionId)
    } catch (err) {
      setError(errorText(err, 'The message to the agent was refused'))
    } finally {
      setBusy(false)
    }
  }

  const side = (path: string, which: MergeSide) =>
    run(() => takeMergeSide(props.sessionId, path, which), 'Could not keep that version')
  const proceed = (landAnyway = false) =>
    run(() => continueMerge(props.sessionId, landAnyway), 'The merge could not continue')
  const abort = () => run(() => abortMerge(props.sessionId), 'The merge could not be aborted')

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
      <Match when={current()?.status === 'conflicted' && current()}>
        {(merge) => (
          <section class={styles.card} data-testid="merge-conflict">
            <h3 class={styles.titleWarn}>
              {sync() ? 'Sync conflict' : 'Merge conflict'}
              {rebaseStep()}
            </h3>
            <Show
              when={sync()}
              fallback={
                <p class={styles.lede}>
                  Merging <code>{props.worktree.branch}</code> into <code>{target()}</code> stopped
                  in the worktree. Nothing in the main checkout changed.
                </p>
              }
            >
              <p class={styles.lede} data-testid="sync-conflict">
                Rebasing <code>{props.worktree.branch}</code> onto <code>{target()}</code> stopped
                in the worktree. Continue finishes the sync; nothing lands anywhere.
              </p>
            </Show>
            <ul class={styles.files}>
              <For each={merge().files}>
                {(path) => (
                  <li class={styles.fileRow}>
                    <code class={styles.filePath}>{path}</code>
                    <button
                      type="button"
                      class={styles.secondary}
                      disabled={busy()}
                      onClick={() => void side(path, 'session')}
                    >
                      Keep the session's
                    </button>
                    <button
                      type="button"
                      class={styles.secondary}
                      disabled={busy()}
                      onClick={() => void side(path, 'target')}
                    >
                      {sync() ? "Keep the base's" : "Keep the target's"}
                    </button>
                  </li>
                )}
              </For>
            </ul>
            <p class={styles.note}>
              Or resolve it yourself in <code>{props.worktree.path}</code>{' '}
              <button
                type="button"
                class={styles.link}
                onClick={() => copy('path', props.worktree.path)}
              >
                {copied() === 'path' ? 'Copied' : 'Copy path'}
              </button>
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
                disabled={busy()}
                onClick={() => void ask('resolve')}
              >
                Ask the agent to resolve
              </button>
            </div>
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
