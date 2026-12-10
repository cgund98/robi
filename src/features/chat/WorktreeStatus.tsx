import { createResource, createSignal, For, Match, Show, Switch } from 'solid-js'

import { decideWorktree, getWorktree, type Worktree, type WorktreeAction } from '../../api/sessions'
import { worktrees } from '../../state/worktreeStore'
import { cleanupText } from './cleanupSteps'
import { MergeCard } from './MergeCard'
import { phaseLabel } from './worktreeSteps'
import styles from './WorktreeStatus.module.css'

export type WorktreeStatusProps = {
  sessionId: string
  worktree: Worktree | null | undefined
  /** Called after a decision lands, so the session row is read again. */
  onDecided: (sessionId: string) => void
}

/**
 * What the session's worktree needs, above the composer: a card when setup
 * waits for approval or failed, and a muted line when the session works in the
 * workspace root for a reason. Setup in progress is the transcript's
 * `WorktreeSetupItem`. A merge that stopped in the tree gets `MergeCard`.
 */
export function WorktreeStatus(props: WorktreeStatusProps) {
  const state = () => props.worktree?.state ?? null
  const needsDetail = () => state() === 'awaiting_setup' || state() === 'setup_failed'
  const [detail, { refetch }] = createResource(
    () => (needsDetail() ? `${props.sessionId}:${state()}:${props.worktree?.message ?? ''}` : null),
    () => getWorktree(props.sessionId)
  )
  const [deciding, setDeciding] = createSignal(false)
  const [error, setError] = createSignal<string | null>(null)
  const [copied, setCopied] = createSignal(false)

  const decide = async (action: WorktreeAction) => {
    setDeciding(true)
    setError(null)
    try {
      await decideWorktree(props.sessionId, action)
      props.onDecided(props.sessionId)
      void refetch()
    } catch (err) {
      setError(err instanceof Error ? err.message : 'The worktree decision was refused')
    } finally {
      setDeciding(false)
    }
  }

  const copyLog = (path: string) => {
    void navigator.clipboard.writeText(path).then(() => {
      setCopied(true)
      setTimeout(() => setCopied(false), 1500)
    })
  }

  return (
    <div class={styles.column}>
      <Show
        when={
          props.worktree && (props.worktree.merge_target || worktrees.landed[props.sessionId])
            ? props.worktree
            : null
        }
      >
        {(worktree) => (
          <MergeCard
            sessionId={props.sessionId}
            worktree={worktree()}
            onChanged={props.onDecided}
          />
        )}
      </Show>
      <Switch>
        <Match when={state() === 'awaiting_setup'}>
          <section class={styles.card} data-testid="worktree-approval">
            <h3 class={styles.titleWarn}>Worktree setup needs your approval</h3>
            <p class={styles.lede}>
              <code>.robi/sandbox.toml</code> runs these commands for{' '}
              <code>{props.worktree?.branch}</code>. Approve once for this setup, or skip it for
              this session.
            </p>
            <Show when={detail()}>
              {(info) => (
                <>
                  <Commands title="On this machine" commands={info().host_commands} />
                  <Show when={info().host_commands.length > 0 && !info().host_setup_enabled}>
                    <p class={styles.note}>
                      Host setup is off on this machine (<code>worktree_host_setup</code>); these
                      will be skipped.
                    </p>
                  </Show>
                  <Commands title="In the sandbox" commands={info().sandbox_commands} />
                  <Show when={info().include.length > 0}>
                    <p class={styles.note}>
                      Copies from the workspace: <code>{info().include.join(', ')}</code>
                    </p>
                  </Show>
                </>
              )}
            </Show>
            <div class={styles.actions}>
              <button
                type="button"
                class={styles.secondary}
                disabled={deciding()}
                onClick={() => void decide('skip')}
              >
                Skip for this session
              </button>
              <button
                type="button"
                class={styles.primary}
                disabled={deciding()}
                onClick={() => void decide('approve')}
              >
                Approve
              </button>
            </div>
          </section>
        </Match>
        <Match when={state() === 'setup_failed'}>
          <section class={styles.card} data-testid="worktree-failed">
            <h3 class={styles.titleDanger}>
              Worktree setup failed · {phaseLabel(props.worktree?.setup_phase)}
            </h3>
            <Show when={props.worktree?.message}>
              {(message) => <pre class={styles.output}>{message()}</pre>}
            </Show>
            <Show when={detail()?.log_path}>
              {(path) => (
                <p class={styles.note}>
                  Full log: <code>{path()}</code>{' '}
                  <button type="button" class={styles.link} onClick={() => copyLog(path())}>
                    {copied() ? 'Copied' : 'Copy path'}
                  </button>
                </p>
              )}
            </Show>
            <p class={styles.note}>
              Fix <code>.robi/sandbox.toml</code> and retry. Your message waits until the worktree
              is ready.
            </p>
            <div class={styles.actions}>
              <Show when={props.worktree?.setup_phase !== 'create'}>
                <button
                  type="button"
                  class={styles.secondary}
                  disabled={deciding()}
                  onClick={() => void decide('continue_without_setup')}
                >
                  Continue without setup
                </button>
              </Show>
              <button
                type="button"
                class={styles.primary}
                disabled={deciding()}
                onClick={() => void decide('retry')}
              >
                Retry
              </button>
            </div>
          </section>
        </Match>
        <Match when={state() === 'removing'}>
          <p class={styles.quiet} role="status" data-testid="worktree-removing">
            {cleanupText(props.sessionId, 'remove')}
          </p>
        </Match>
        {/* A root session's reason is the top bar's "No worktree" tooltip. */}
        <Match when={state() === 'ready' && props.worktree?.message}>
          <p class={styles.quiet} data-testid="worktree-note">
            {props.worktree?.message}
          </p>
        </Match>
      </Switch>
      <Show when={error()}>
        <p class={styles.error} role="alert">
          {error()}
        </p>
      </Show>
    </div>
  )
}

function Commands(props: { title: string; commands: string[] }) {
  return (
    <Show when={props.commands.length > 0}>
      <p class={styles.field}>{props.title}</p>
      <pre class={styles.commands}>
        <For each={props.commands}>{(command) => <>{`$ ${command}\n`}</>}</For>
      </pre>
    </Show>
  )
}
