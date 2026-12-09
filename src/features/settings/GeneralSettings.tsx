import { createEffect, createSignal, onCleanup, Show } from 'solid-js'

import { deleteSetting, getSettings, putSetting, SETTING_KEYS } from '../../api/settings'
import styles from './Settings.module.css'
import { workspaces } from '../../state/workspaceStore'
import { DisplaySettings } from './DisplaySettings'
import { EditorSettings } from './EditorSettings'
import { ModelDefaults } from './ModelDefaults'

export function GeneralSettings() {
  const active = () =>
    workspaces.workspaces.find((workspace) => workspace.id === workspaces.activeWorkspaceId) ?? null
  const [maxIterations, setMaxIterations] = createSignal('50')
  const [subagentIterations, setSubagentIterations] = createSignal('50')
  const [subagentTimeout, setSubagentTimeout] = createSignal('120')
  const [toolTimeout, setToolTimeout] = createSignal('120')
  const [error, setError] = createSignal<string | null>(null)
  const saved = {
    iterations: '50',
    subagentIterations: '50',
    subagentTimeout: '120',
    toolTimeout: '120'
  }

  createEffect(() => {
    if (!workspaces.loaded) {
      void workspaces.loadWorkspaces()
    }
  })

  createEffect(() => {
    let cancelled = false
    void (async () => {
      try {
        const [iterations, subagent, subagentTimeoutSetting, toolTimeoutSetting] =
          await getSettings([
            SETTING_KEYS.maxIterations,
            SETTING_KEYS.subagentMaxIterations,
            SETTING_KEYS.subagentTimeoutSeconds,
            SETTING_KEYS.toolTimeoutSeconds
          ])
        if (cancelled) {
          return
        }
        const turns = iterations.value ?? '50'
        const childTurns = subagent.value ?? '50'
        const childTimeout = subagentTimeoutSetting.value ?? '120'
        const shellTimeout = toolTimeoutSetting.value ?? '120'
        saved.iterations = turns
        saved.subagentIterations = childTurns
        saved.subagentTimeout = childTimeout
        saved.toolTimeout = shellTimeout
        setMaxIterations(turns)
        setSubagentIterations(childTurns)
        setSubagentTimeout(childTimeout)
        setToolTimeout(shellTimeout)
      } catch (err: unknown) {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : 'Failed to load settings')
        }
      }
    })()
    onCleanup(() => {
      cancelled = true
    })
  })

  async function savePaths(
    key: string,
    value: string,
    savedKey: keyof typeof saved,
    restore: (value: string) => void
  ) {
    setError(null)
    const trimmed = value.trim()
    if (trimmed === saved[savedKey]) {
      restore(trimmed)
      return
    }
    try {
      if (trimmed.length === 0) {
        await deleteSetting(key)
      } else {
        await putSetting(key, trimmed, false)
      }
      saved[savedKey] = trimmed
      restore(trimmed)
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : 'Failed to save setting')
    }
  }

  return (
    <>
      <h1 class={styles.title}>General</h1>
      <DisplaySettings />
      <ModelDefaults />
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>Workspace</h2>
        <div class={styles.card}>
          <div class={styles.row}>
            <div class={styles.copy}>
              <div class={styles.label}>Active workspace</div>
              <div class={styles.hint}>
                {active() ? active()!.root : 'No workspace selected. Open one from Workspaces.'}
              </div>
            </div>
            <input
              class={`${styles.input} ${styles.control}`}
              value={active()?.name ?? ''}
              readOnly
              aria-label="Workspace"
            />
          </div>
        </div>
      </section>
      <EditorSettings />
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>Agent</h2>
        <p class={styles.sectionHint}>The turn budget for the main conversation.</p>
        <div class={styles.card}>
          <NumberRow
            label="Max iterations"
            hint="Model turns in one reply. Tool calls inside a turn do not count. The next turn uses this. From 1 to 500."
            ariaLabel="Max iterations"
            value={maxIterations()}
            onInput={setMaxIterations}
            onBlur={() => {
              if (maxIterations().trim().length === 0) {
                setMaxIterations(saved.iterations)
                return
              }
              void savePaths(
                SETTING_KEYS.maxIterations,
                maxIterations(),
                'iterations',
                setMaxIterations
              )
            }}
          />
          <NumberRow
            label="Tool timeout"
            hint="Seconds before a shell command is killed. The next command uses this. From 1 to 3600."
            ariaLabel="Tool timeout"
            value={toolTimeout()}
            onInput={setToolTimeout}
            onBlur={() => {
              if (toolTimeout().trim().length === 0) {
                setToolTimeout(saved.toolTimeout)
                return
              }
              void savePaths(
                SETTING_KEYS.toolTimeoutSeconds,
                toolTimeout(),
                'toolTimeout',
                setToolTimeout
              )
            }}
          />
        </div>
      </section>
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>Subagents</h2>
        <p class={styles.sectionHint}>
          Limits for one explore or general child. The next delegated task uses these.
        </p>
        <div class={styles.card}>
          <NumberRow
            label="Max iterations"
            hint="Model turns for one child. From 1 to 500."
            ariaLabel="Subagent max iterations"
            value={subagentIterations()}
            onInput={setSubagentIterations}
            onBlur={() => {
              if (subagentIterations().trim().length === 0) {
                setSubagentIterations(saved.subagentIterations)
                return
              }
              void savePaths(
                SETTING_KEYS.subagentMaxIterations,
                subagentIterations(),
                'subagentIterations',
                setSubagentIterations
              )
            }}
          />
          <NumberRow
            label="Timeout"
            hint="Seconds before the child is stopped. From 1 to 3600."
            ariaLabel="Subagent timeout"
            value={subagentTimeout()}
            onInput={setSubagentTimeout}
            onBlur={() => {
              if (subagentTimeout().trim().length === 0) {
                setSubagentTimeout(saved.subagentTimeout)
                return
              }
              void savePaths(
                SETTING_KEYS.subagentTimeoutSeconds,
                subagentTimeout(),
                'subagentTimeout',
                setSubagentTimeout
              )
            }}
          />
        </div>
      </section>
      <Show when={error()}>
        <p class={`${styles.status} ${styles.statusError}`}>{error()}</p>
      </Show>
    </>
  )
}

function NumberRow(props: {
  label: string
  hint: string
  ariaLabel: string
  value: string
  onInput: (value: string) => void
  onBlur: () => void
}) {
  return (
    <div class={styles.row}>
      <div class={styles.copy}>
        <div class={styles.label}>{props.label}</div>
        <div class={styles.hint}>{props.hint}</div>
      </div>
      <input
        class={`${styles.input} ${styles.control} ${styles.number}`}
        inputMode="numeric"
        aria-label={props.ariaLabel}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
        onBlur={() => props.onBlur()}
      />
    </div>
  )
}
