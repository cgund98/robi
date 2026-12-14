import { Dialog } from '@kobalte/core/dialog'
import { createResource, createSignal, For, Match, onCleanup, Show, Switch } from 'solid-js'

import {
  askAgentToFixHooks,
  commitChanges,
  draftCommitMessage,
  previewCommit,
  squashWorktree,
  type CommitPreview,
  type CommitResult,
  type HookMode
} from '../../api/worktrees'
import { Busy } from '../../components/ui/Spinner'
import { createNextStep } from './nextStep'
import { createRememberedChoice } from './rememberedChoice'
import styles from './Worktrees.module.css'
import { plural } from './worktreeText'

export type CommitDialogMode = 'commit' | 'squash'

export type CommitDialogProps = {
  sessionId: string
  mode: CommitDialogMode
  onClose: () => void
  /** Called after the branch changed, so the session row is read again. */
  onChanged: (sessionId: string) => void
  /**
   * Called once a commit landed, before the dialog closes, with whether the
   * user asked for the push dialog next.
   */
  onCommitted?: (pushNext: boolean) => void
  /**
   * Offer a "Then push" checkbox, remembered per mode on this machine. Off
   * where the caller pushes on its own, as the feedback panel's Commit and push.
   */
  offerPush?: boolean
}

/** What stopped the last attempt, if anything. */
type Stop = { kind: 'approve'; hooks: string[] } | { kind: 'refused'; output: string } | null

function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback
}

/** The submit button's words. */
export function commitLabel(preview: CommitPreview, mode: CommitDialogMode, count: number): string {
  if (mode === 'squash') {
    return `Squash ${plural(preview.commits.length, 'commit', 'commits')}`
  }
  if (preview.commit_style === 'single' && preview.commits.length > 0) {
    return `Fold ${plural(count, 'file', 'files')} into the commit`
  }
  return `Commit ${plural(count, 'file', 'files')}`
}

/**
 * Commit the tree's changes, or squash the branch, from the window bar. The
 * message starts as a model's draft, filled in when it arrives unless the
 * user has typed. A squash can keep the first commit's message instead, and
 * then no draft is asked for. The repository's commit hooks run on the host: the first
 * run of a set asks for approval, and a refusal shows the hook's output with
 * "Ask the agent to fix" and "Commit without hooks". Mounted while it is open.
 */
export function CommitDialog(props: CommitDialogProps) {
  // The first read also starts the first draft, once there is something to
  // describe. Later reads (after a failed attempt) leave the message alone.
  let started = false
  const [preview, { refetch }] = createResource(async () => {
    const current = await previewCommit(props.sessionId)
    if (!started) {
      started = true
      start(current)
    }
    return current
  })
  const [deselected, setDeselected] = createSignal<ReadonlySet<string>>(new Set())
  const [message, setMessage] = createSignal('')
  const [typed, setTyped] = createSignal(false)
  const [drafting, setDrafting] = createSignal(false)
  const [includeUncommitted, setIncludeUncommitted] = createSignal(false)
  const [busy, setBusy] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)
  const [stop, setStop] = createSignal<Stop>(null)
  const [asked, setAsked] = createSignal(false)
  const [pushNext, setPushNext] = createNextStep(
    props.mode === 'squash' ? 'squash.push' : 'commit.push'
  )

  const [keepMessage, setKeepMessage] = createRememberedChoice('robi.squash.keepMessage')

  /** The first commit's message, when the squash is to keep it. */
  const keptMessage = (current = preview()) =>
    props.mode === 'squash' && keepMessage() ? (current?.first_message ?? null) : null
  /** What the commit will say. What the user typed or a model drafted stays in `message`. */
  const finalMessage = () => keptMessage() ?? message()

  let drafts: AbortController | null = null
  onCleanup(() => drafts?.abort())

  const approval = () => {
    const current = stop()
    return current?.kind === 'approve' ? current.hooks : null
  }
  const refusal = () => {
    const current = stop()
    return current?.kind === 'refused' ? current.output : null
  }
  const files = () => preview()?.files ?? []
  const chosen = () => files().filter((file) => !deselected().has(file.path))
  const allChosen = () => chosen().length === files().length

  /** Ask the model for a message; it fills the field only if the user has not typed. */
  const draft = async (force = false) => {
    drafts?.abort()
    const controller = new AbortController()
    drafts = controller
    setDrafting(true)
    try {
      const text = await draftCommitMessage(
        props.sessionId,
        props.mode === 'squash'
          ? { kind: 'squash', includeUncommitted: includeUncommitted() }
          : { kind: 'commit', paths: allChosen() ? null : chosen().map((file) => file.path) },
        controller.signal
      )
      if (!controller.signal.aborted && (force || !typed())) {
        setMessage(text)
        setTyped(false)
      }
    } catch {
      // No draft is fine: the field stays as it is.
    } finally {
      if (drafts === controller) {
        setDrafting(false)
      }
    }
  }

  const start = (current: CommitPreview) => {
    const something =
      props.mode === 'squash' ? current.commits.length > 0 : current.files.length > 0
    if (current.blocked || !something) {
      return
    }
    // An amend starts from the existing message, so the field is never empty
    // while the draft is on its way.
    if (props.mode === 'commit' && current.commit_style === 'single' && current.head_message) {
      setMessage(current.head_message)
    }
    if (keptMessage(current) === null) {
      void draft()
    }
  }

  /** Keeping the message needs no draft; going back asks for one unless the user typed. */
  const changeKeepMessage = (keep: boolean) => {
    setKeepMessage(keep)
    if (keep) {
      drafts?.abort()
    } else if (!typed()) {
      void draft()
    }
  }

  const toggle = (path: string) => {
    const next = new Set(deselected())
    if (next.has(path)) {
      next.delete(path)
    } else {
      next.add(path)
    }
    setDeselected(next)
  }

  const finish = (result: CommitResult) => {
    if (result.status === 'committed') {
      props.onChanged(props.sessionId)
      props.onCommitted?.(Boolean(props.offerPush) && pushNext())
      props.onClose()
      return
    }
    if (result.status === 'hooks_need_approval') {
      setStop({ kind: 'approve', hooks: result.hooks })
      return
    }
    setStop({ kind: 'refused', output: result.output ?? 'The commit was refused' })
  }

  const submit = async (hooks: HookMode, approveHooks = false) => {
    const text = finalMessage().trim()
    if (!text || busy()) {
      return
    }
    setBusy(true)
    setError(null)
    setAsked(false)
    try {
      const result =
        props.mode === 'squash'
          ? await squashWorktree(props.sessionId, {
              message: text,
              includeUncommitted: includeUncommitted(),
              hooks,
              approveHooks
            })
          : await commitChanges(props.sessionId, {
              message: text,
              paths: allChosen() ? null : chosen().map((file) => file.path),
              hooks,
              approveHooks
            })
      finish(result)
    } catch (err) {
      setError(errorText(err, props.mode === 'squash' ? 'The squash failed' : 'The commit failed'))
      void refetch()
    } finally {
      setBusy(false)
    }
  }

  const ask = async () => {
    setBusy(true)
    setError(null)
    try {
      await askAgentToFixHooks(props.sessionId)
      setAsked(true)
      props.onChanged(props.sessionId)
    } catch (err) {
      setError(errorText(err, 'The message to the agent was refused'))
    } finally {
      setBusy(false)
    }
  }

  const keepOpen = (event: Event) => {
    if (busy()) {
      event.preventDefault()
    }
  }

  const canSubmit = () => {
    const current = preview()
    if (!current || current.blocked || busy() || !finalMessage().trim()) {
      return false
    }
    if (props.mode === 'squash') {
      return (
        current.commits.length >= 2 ||
        (current.commits.length === 1 && includeUncommitted() && current.files.length > 0)
      )
    }
    return chosen().length > 0
  }

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next && !busy()) {
          props.onClose()
        }
      }}
    >
      <Dialog.Portal>
        <Dialog.Overlay class={styles.overlay} />
        <Dialog.Content
          class={styles.panel}
          data-testid="commit-dialog"
          onEscapeKeyDown={keepOpen}
          onPointerDownOutside={keepOpen}
        >
          <Dialog.Title class={styles.heading}>
            {props.mode === 'squash' ? 'Squash commits' : 'Commit changes'}
          </Dialog.Title>
          <Show
            when={preview()}
            fallback={
              <Show
                when={preview.error}
                fallback={
                  <p class={styles.hint} data-testid="commit-reading">
                    <Busy>Reading the changes…</Busy>
                  </p>
                }
              >
                <p class={styles.error} role="alert">
                  {errorText(preview.error, 'Failed to read the changes')}
                </p>
              </Show>
            }
          >
            {(current) => (
              <form
                onSubmit={(event) => {
                  event.preventDefault()
                  void submit('run')
                }}
              >
                <Show when={current().blocked}>
                  {(reason) => <p class={styles.warning}>{reason()}</p>}
                </Show>

                <Show when={props.mode === 'commit'}>
                  <div class={styles.field}>
                    <span class={styles.label}>
                      {plural(chosen().length, 'file', 'files')} of {files().length} on{' '}
                      <code>{current().branch}</code>
                      {' · '}
                      <span class={styles.added}>+{current().insertions}</span>{' '}
                      <span class={styles.removed}>−{current().deletions}</span>
                    </span>
                    <Show
                      when={files().length > 0}
                      fallback={<p class={styles.hint}>The worktree has no changes to commit.</p>}
                    >
                      <ul class={styles.fileList} data-testid="commit-files">
                        <For each={files()}>
                          {(file) => (
                            <li>
                              <label class={styles.fileItem}>
                                <input
                                  type="checkbox"
                                  checked={!deselected().has(file.path)}
                                  onChange={() => toggle(file.path)}
                                  aria-label={file.path}
                                />
                                <span class={styles.filePath} title={file.path}>
                                  {file.path}
                                </span>
                                <span class={styles.fileStatus}>{file.status}</span>
                              </label>
                            </li>
                          )}
                        </For>
                      </ul>
                    </Show>
                    <Show
                      when={current().commit_style === 'single' && current().commits.length > 0}
                    >
                      <p class={styles.hint} data-testid="commit-folds">
                        This branch keeps one commit, so this folds into{' '}
                        <code>{current().commits[current().commits.length - 1]?.subject}</code>.
                        Undo squash puts the old commit back.
                      </p>
                    </Show>
                  </div>
                </Show>

                <Show when={props.mode === 'squash'}>
                  <div class={styles.field}>
                    <span class={styles.label}>
                      {plural(current().commits.length, 'commit', 'commits')} on{' '}
                      <code>{current().branch}</code> become one
                    </span>
                    <pre class={styles.files} data-testid="squash-commits">
                      {current()
                        .commits.map((commit) => `${commit.sha.slice(0, 7)} ${commit.subject}`)
                        .join('\n')}
                    </pre>
                    <Show when={current().files.length > 0}>
                      <label class={styles.choice}>
                        <input
                          type="checkbox"
                          checked={includeUncommitted()}
                          onChange={(event) => {
                            setIncludeUncommitted(event.currentTarget.checked)
                            if (keptMessage() === null) {
                              void draft()
                            }
                          }}
                          data-testid="squash-include"
                        />
                        Include{' '}
                        {plural(current().files.length, 'uncommitted file', 'uncommitted files')}
                      </label>
                    </Show>
                    <Show when={current().first_message}>
                      <label class={styles.choice}>
                        <input
                          type="checkbox"
                          checked={keepMessage()}
                          onChange={(event) => changeKeepMessage(event.currentTarget.checked)}
                          data-testid="squash-keep-message"
                        />
                        Use the original commit's message
                      </label>
                    </Show>
                    <p class={styles.hint}>Undo squash puts the commits back.</p>
                  </div>
                </Show>

                <Show when={keptMessage() === null}>
                  <label class={styles.field}>
                    <span class={styles.label}>
                      Message
                      <Show when={drafting()}>
                        {' '}
                        <span class={styles.hint} data-testid="commit-drafting">
                          <Busy>drafting…</Busy>
                        </span>
                      </Show>
                      <Show when={!drafting()}>
                        {' '}
                        <button
                          type="button"
                          class={styles.link}
                          onClick={() => void draft(true)}
                          data-testid="commit-redraft"
                        >
                          Draft again
                        </button>
                      </Show>
                    </span>
                    <textarea
                      class={styles.message}
                      value={message()}
                      spellcheck={false}
                      aria-label="Commit message"
                      data-testid="commit-message"
                      onInput={(event) => {
                        setMessage(event.currentTarget.value)
                        setTyped(true)
                      }}
                    />
                  </label>
                </Show>

                <Show when={current().hooks.length > 0 && !stop()}>
                  <p class={styles.hint}>
                    Runs {current().hooks.join(', ')} on this machine
                    {current().hooks_approved ? '.' : ', after you approve them.'}
                  </p>
                </Show>

                <Switch>
                  <Match when={approval()}>
                    {(hooks) => (
                      <div class={styles.warning} data-testid="commit-approve-hooks">
                        <p>
                          This repository's {hooks().join(', ')} hooks run on this machine, outside
                          the sandbox. Approve them to run them on every commit until they change.
                        </p>
                      </div>
                    )}
                  </Match>
                  <Match when={refusal() !== null && refusal()}>
                    {(output) => (
                      <div data-testid="commit-refused">
                        <p class={styles.error}>The commit was refused:</p>
                        <pre class={styles.files}>{output()}</pre>
                        <Show when={asked()}>
                          <p class={styles.hint}>
                            Sent to the agent. When its turn ends, commit again.
                          </p>
                        </Show>
                      </div>
                    )}
                  </Match>
                </Switch>

                <Show when={error()}>
                  <p class={styles.error} role="alert">
                    {error()}
                  </p>
                </Show>

                <Show when={props.offerPush}>
                  <label class={styles.check}>
                    <input
                      type="checkbox"
                      checked={pushNext()}
                      data-testid="commit-push-next"
                      onChange={(event) => setPushNext(event.currentTarget.checked)}
                    />
                    Then push the branch
                  </label>
                </Show>

                <div class={styles.actions}>
                  <button
                    type="button"
                    class={styles.button}
                    disabled={busy()}
                    onClick={() => props.onClose()}
                  >
                    Cancel
                  </button>
                  <Switch
                    fallback={
                      <button
                        type="submit"
                        class={styles.primary}
                        disabled={!canSubmit()}
                        data-testid="commit-submit"
                      >
                        <Show
                          when={busy()}
                          fallback={commitLabel(current(), props.mode, chosen().length)}
                        >
                          <Busy>{props.mode === 'squash' ? 'Squashing…' : 'Committing…'}</Busy>
                        </Show>
                      </button>
                    }
                  >
                    <Match when={approval()}>
                      <button
                        type="button"
                        class={styles.button}
                        disabled={!canSubmit()}
                        onClick={() => void submit('skip')}
                        data-testid="commit-skip-hooks"
                      >
                        Commit without hooks
                      </button>
                      <button
                        type="button"
                        class={styles.primary}
                        disabled={!canSubmit()}
                        onClick={() => void submit('run', true)}
                        data-testid="commit-approve"
                      >
                        Approve and commit
                      </button>
                    </Match>
                    <Match when={refusal() !== null}>
                      <button
                        type="button"
                        class={styles.button}
                        disabled={!canSubmit()}
                        onClick={() => void submit('skip')}
                        data-testid="commit-skip-hooks"
                      >
                        Commit without hooks
                      </button>
                      <button
                        type="button"
                        class={styles.button}
                        disabled={!canSubmit()}
                        onClick={() => void submit('run')}
                      >
                        Try again
                      </button>
                      <button
                        type="button"
                        class={styles.primary}
                        disabled={busy() || asked()}
                        onClick={() => void ask()}
                        data-testid="commit-ask-agent"
                      >
                        Ask the agent to fix
                      </button>
                    </Match>
                  </Switch>
                </div>
              </form>
            )}
          </Show>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog>
  )
}
