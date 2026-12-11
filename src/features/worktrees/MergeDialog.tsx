import { Dialog } from '@kobalte/core/dialog'
import { createResource, createSignal, For, onCleanup, Show } from 'solid-js'
import { Busy } from '../../components/ui/Spinner'

import {
  commitWorktree,
  previewMerge,
  startMerge,
  type MergeFrom,
  type MergePreview,
  type MergeStatus,
  type MergeStrategy
} from '../../api/worktrees'
import { worktrees } from '../../state/worktreeStore'
import { MergeButton } from './MergeButton'
import { readMergeStrategy, writeMergeStrategy } from './mergeStrategy'
import styles from './Worktrees.module.css'
import { plural, shortCommit } from './worktreeText'

/** How long the target field waits after a keystroke before it previews again. */
export const TARGET_DEBOUNCE_MS = 300

export type MergeDialogProps = {
  /** Called when a merge starts or lands, so the session row is read again. */
  onChanged: (sessionId: string) => void
}

type PreviewRead = { ok: true; preview: MergePreview } | { ok: false; error: string }

function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback
}

/** The line under the target field: where the branch is, or why it is refused. */
export function targetStatusText(preview: MergePreview): string {
  const target = preview.target
  if (!target) {
    return 'The main checkout is detached. Name a branch to merge into.'
  }
  switch (preview.target_status) {
    case 'host':
      return `${target} · checked out in the main checkout`
    case 'existing':
      return preview.checked_out_at
        ? `${target} · checked out at ${preview.checked_out_at}`
        : `${target} · exists, not checked out`
    case 'new':
      return `${target} · new branch`
    default:
      return `${target} · ${preview.target_refusal ?? 'cannot be merged into'}`
  }
}

/**
 * Land a session's branch on a target branch. Opened from the worktrees list
 * and the window-bar chip, for the session in `worktrees.mergeSessionId`.
 * A conflict, a failed check, or a blocked host closes the dialog: the card
 * above the composer takes the merge from there.
 */
export function MergeDialog(props: MergeDialogProps) {
  return (
    <Dialog
      open={worktrees.mergeSessionId !== null}
      onOpenChange={(next) => {
        if (!next) {
          worktrees.closeMerge()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Overlay class={styles.overlay} />
        <Dialog.Content class={styles.panel} data-testid="merge-dialog">
          <Show when={worktrees.mergeSessionId} keyed>
            {(sessionId) => <MergeForm sessionId={sessionId} onChanged={props.onChanged} />}
          </Show>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}

function MergeForm(props: { sessionId: string; onChanged: (sessionId: string) => void }) {
  // Null until the user types: the field shows the server's default target.
  const [targetInput, setTargetInput] = createSignal<string | null>(null)
  const [queryTarget, setQueryTarget] = createSignal<string | null>(null)
  const [from, setFrom] = createSignal<MergeFrom>('host')
  // The menu's last pick on this machine wins over `worktree_merge_strategy`.
  const [strategyChoice, setStrategyChoice] = createSignal<MergeStrategy | null>(
    readMergeStrategy()
  )
  const chooseStrategy = (next: MergeStrategy) => {
    setStrategyChoice(next)
    writeMergeStrategy(next)
  }
  const [messageInput, setMessageInput] = createSignal<string | null>(null)
  const [commitInput, setCommitInput] = createSignal<string | null>(null)
  const [remove, setRemove] = createSignal(true)
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)
  const [result, setResult] = createSignal<MergeStatus | null>(null)
  const [copied, setCopied] = createSignal(false)

  let debounce: ReturnType<typeof setTimeout> | undefined
  onCleanup(() => clearTimeout(debounce))

  const [preview, { refetch }] = createResource(
    () => ({
      target: queryTarget(),
      from: from(),
      tick: worktrees.ticks[props.sessionId] ?? 0
    }),
    async (key): Promise<PreviewRead> => {
      try {
        return {
          ok: true,
          preview: await previewMerge(props.sessionId, { target: key.target, from: key.from })
        }
      } catch (err) {
        return { ok: false, error: errorText(err, 'Failed to preview the merge') }
      }
    }
  )

  const data = () => {
    const read = preview.latest
    return read && read.ok ? read.preview : null
  }
  const loadError = () => {
    const read = preview.latest
    return read && !read.ok ? read.error : null
  }
  const shownTarget = () => targetInput() ?? data()?.target ?? ''
  const strategy = (): MergeStrategy =>
    strategyChoice() ?? (data()?.strategy as MergeStrategy | undefined) ?? 'rebase'
  const message = () => messageInput() ?? data()?.message ?? ''
  const commitMessage = () => commitInput() ?? data()?.message ?? ''
  // The preview on screen is for an older name while a keystroke waits.
  const stale = () => preview.loading || (targetInput() !== null && targetInput() !== queryTarget())
  const running = () => {
    const status = data()?.merge.status
    return status !== undefined && status !== 'idle' && status !== 'merged'
  }
  const blockedReason = (): string | null => {
    const current = data()
    if (!current) {
      return null
    }
    if (current.unavailable) {
      return current.unavailable
    }
    // While this dialog's own request runs, the row already holds its merge and
    // the preview refetched on that update reports it. That is not another one.
    if (running() && !busy()) {
      return 'A merge is already running for this session. The card above the composer has it.'
    }
    return null
  }
  const dirty = () => (data()?.tree_dirty.length ?? 0) > 0
  const canMerge = () => {
    const current = data()
    return Boolean(
      current &&
      !stale() &&
      !busy() &&
      !blockedReason() &&
      current.target &&
      current.target_status !== 'refused' &&
      current.tree_dirty.length === 0
    )
  }

  const onTargetInput = (value: string) => {
    setTargetInput(value)
    clearTimeout(debounce)
    debounce = setTimeout(() => {
      const trimmed = value.trim()
      setQueryTarget(trimmed.length > 0 ? trimmed : null)
    }, TARGET_DEBOUNCE_MS)
  }

  const commit = async () => {
    setBusy(true)
    setError(null)
    try {
      await commitWorktree(props.sessionId, commitMessage())
      void refetch()
    } catch (err) {
      setError(errorText(err, 'Failed to commit the changes'))
    } finally {
      setBusy(false)
    }
  }

  const merge = async () => {
    const current = data()
    if (!current) {
      return
    }
    setBusy(true)
    setError(null)
    try {
      const status = await startMerge(props.sessionId, {
        target: current.target,
        from: current.target_status === 'new' ? from() : null,
        strategy: strategy(),
        message: message(),
        remove: remove()
      })
      props.onChanged(props.sessionId)
      if (status.status === 'merged') {
        setResult(status)
      } else {
        worktrees.closeMerge()
        worktrees.noteMergeStatus(props.sessionId, status)
      }
    } catch (err) {
      setError(errorText(err, 'The merge did not start'))
    } finally {
      setBusy(false)
    }
  }

  const copy = (text: string) => {
    void navigator.clipboard.writeText(text).then(() => {
      setCopied(true)
      setTimeout(() => setCopied(false), 1500)
    })
  }

  const listId = `merge-targets-${props.sessionId}`

  return (
    <Show
      when={result()}
      fallback={
        <>
          <Dialog.Title class={styles.heading}>Merge worktree</Dialog.Title>
          <Show
            when={data()}
            fallback={
              <p class={styles.empty}>
                {loadError() ?? (preview.loading ? <Busy>Reading the branch…</Busy> : '')}
              </p>
            }
          >
            {(current) => (
              <div class={styles.scroll}>
                <p class={styles.subhead}>
                  From <code class={styles.mono}>{current().session_branch}</code>
                </p>

                <section
                  class={dirty() ? styles.section : styles.sectionMuted}
                  data-testid="merge-commit-section"
                  aria-disabled={!dirty()}
                >
                  <h3 class={styles.sectionHeader}>
                    <span>Commit changes</span>
                    <span class={styles.sectionMeta}>
                      {dirty()
                        ? plural(
                            current().tree_dirty.length,
                            'uncommitted file',
                            'uncommitted files'
                          )
                        : 'Nothing to commit'}
                    </span>
                  </h3>
                  <Show when={dirty()}>
                    <div data-testid="merge-tree-dirty">
                      <p class={styles.hint}>The worktree has to be clean before it can merge.</p>
                      <pre class={styles.files}>{current().tree_dirty.join('\n')}</pre>
                      <div class={`${styles.inline} ${styles.sectionRow}`}>
                        <input
                          class={styles.input}
                          type="text"
                          value={commitMessage()}
                          aria-label="Commit message"
                          onInput={(event) => setCommitInput(event.currentTarget.value)}
                        />
                        <button
                          type="button"
                          class={styles.primary}
                          disabled={busy() || commitMessage().trim().length === 0}
                          onClick={() => void commit()}
                        >
                          Commit
                        </button>
                      </div>
                    </div>
                  </Show>
                </section>

                <section
                  class={dirty() ? styles.sectionMuted : styles.section}
                  data-testid="merge-merge-section"
                  aria-disabled={dirty()}
                >
                  <h3 class={styles.sectionHeader}>
                    <span>Merge</span>
                    <Show when={dirty()}>
                      <span class={styles.sectionMeta}>Commit the changes first</span>
                    </Show>
                  </h3>
                  <Show when={!dirty()}>
                    <label class={styles.field}>
                      <span class={styles.label}>Target branch</span>
                      <input
                        class={styles.input}
                        type="text"
                        list={listId}
                        value={shownTarget()}
                        placeholder="Branch name"
                        autocomplete="off"
                        spellcheck={false}
                        aria-label="Target branch"
                        onInput={(event) => onTargetInput(event.currentTarget.value)}
                      />
                      <datalist id={listId}>
                        <For each={current().branches}>
                          {(branch) => (
                            <option value={branch.name}>
                              {branch.is_host
                                ? 'checked out in the main checkout'
                                : branch.checked_out_at
                                  ? `checked out at ${branch.checked_out_at}`
                                  : 'not checked out'}
                            </option>
                          )}
                        </For>
                      </datalist>
                      <span
                        class={
                          current().target_status === 'refused'
                            ? styles.statusRefused
                            : styles.status
                        }
                        data-testid="merge-target-status"
                      >
                        {targetStatusText(current())}
                      </span>
                    </label>

                    <Show when={current().target_status === 'new'}>
                      <div
                        class={styles.optionRow}
                        role="radiogroup"
                        aria-label="Start from"
                        data-testid="merge-start-from"
                      >
                        <span class={styles.optionLabel} aria-hidden="true">
                          Start from
                        </span>
                        <label class={styles.choice}>
                          <input
                            type="radio"
                            name={`merge-from-${props.sessionId}`}
                            checked={from() === 'host'}
                            onChange={() => setFrom('host')}
                          />
                          {current().host_branch ?? 'The main checkout'}
                        </label>
                        <label class={styles.choice}>
                          <input
                            type="radio"
                            name={`merge-from-${props.sessionId}`}
                            checked={from() === 'base'}
                            onChange={() => setFrom('base')}
                          />
                          {current().base_label}
                        </label>
                      </div>
                    </Show>

                    <Show when={current().conflicts.length > 0}>
                      <div class={styles.field} data-testid="merge-conflicts">
                        <span class={styles.warning}>
                          {plural(current().conflicts.length, 'file conflicts', 'files conflict')}{' '}
                          with {current().target}. The merge stops in the worktree for you or the
                          agent to resolve.
                        </span>
                        <pre class={styles.files}>{current().conflicts.join('\n')}</pre>
                      </div>
                    </Show>

                    <Show when={current().host_dirty.length > 0}>
                      <div class={styles.field} data-testid="merge-host-dirty">
                        <span class={styles.warning}>
                          The main checkout has uncommitted changes to{' '}
                          {plural(current().host_dirty.length, 'file', 'files')}. Landing refuses if
                          the merge touches them.
                        </span>
                        <pre class={styles.files}>{current().host_dirty.join('\n')}</pre>
                      </div>
                    </Show>

                    <Show when={current().conflicts.length === 0 && current().target}>
                      <p class={styles.status}>
                        {plural(current().commits, 'commit', 'commits')} ·{' '}
                        {plural(current().files, 'file', 'files')} changed
                        {current().has_check ? ' · the merge check runs before landing' : ''}
                      </p>
                    </Show>

                    <Show when={strategy() !== 'rebase'}>
                      <label class={styles.field}>
                        <span class={styles.label}>Message</span>
                        <input
                          class={styles.input}
                          type="text"
                          value={message()}
                          aria-label="Merge message"
                          onInput={(event) => setMessageInput(event.currentTarget.value)}
                        />
                      </label>
                    </Show>

                    <label class={`${styles.field} ${styles.choice}`}>
                      <span class={styles.inline}>
                        <input
                          type="checkbox"
                          checked={remove()}
                          onChange={(event) => setRemove(event.currentTarget.checked)}
                        />
                        Remove the worktree when done
                      </span>
                    </label>
                  </Show>
                </section>

                <Show when={blockedReason()}>
                  {(reason) => (
                    <p class={styles.error} role="alert" data-testid="merge-unavailable">
                      {reason()}
                    </p>
                  )}
                </Show>
              </div>
            )}
          </Show>
          <Show when={error()}>
            <p class={styles.error} role="alert">
              {error()}
            </p>
          </Show>
          <div class={styles.actions}>
            <button type="button" class={styles.button} onClick={() => worktrees.closeMerge()}>
              Cancel
            </button>
            <MergeButton
              strategy={strategy()}
              target={data()?.target ?? ''}
              commits={data()?.commits ?? 0}
              disabled={!canMerge()}
              busy={busy()}
              onMerge={() => void merge()}
              onSelect={chooseStrategy}
            />
          </div>
        </>
      }
    >
      {(landed) => (
        <>
          <Dialog.Title class={styles.heading}>Merged</Dialog.Title>
          <p class={styles.result} data-testid="merge-result">
            Merged into <code class={styles.mono}>{landed().target}</code> at{' '}
            <code class={styles.mono}>{shortCommit(landed().commit)}</code>.
          </p>
          <p class={styles.status}>
            {landed().removed
              ? 'The worktree was removed. Sending another message recreates it.'
              : 'The worktree stays, with its branch at the landed commit.'}
          </p>
          <Show when={landed().push_command}>
            {(command) => (
              <div class={styles.field}>
                <span class={styles.label}>
                  The branch has no upstream. Robi does not push; run this to publish it:
                </span>
                <div class={styles.command}>
                  <code data-testid="merge-push-command">{command()}</code>
                  <button type="button" class={styles.button} onClick={() => copy(command())}>
                    {copied() ? 'Copied' : 'Copy'}
                  </button>
                </div>
              </div>
            )}
          </Show>
          <div class={styles.actions}>
            <button type="button" class={styles.primary} onClick={() => worktrees.closeMerge()}>
              Done
            </button>
          </div>
        </>
      )}
    </Show>
  )
}
