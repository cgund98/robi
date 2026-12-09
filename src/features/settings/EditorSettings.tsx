import { createEffect, createSignal, onCleanup, onMount, Show } from 'solid-js'

import { deleteSetting, getSettings, putSetting, SETTING_KEYS } from '../../api/settings'
import { editors } from '../../state/editorStore'
import { ChoiceMenu, type ChoiceOption } from '../chat/ChoiceMenu'
import styles from './Settings.module.css'

const SYSTEM = 'system'
const CUSTOM = 'custom'

/**
 * Settings → General → **Editor**: which editor a clicked path opens in.
 *
 * Auto is the first editor found, in the order Zed, Cursor, VS Code. A known
 * editor that was not found is listed with "not found", so its absence explains
 * itself. **Custom command** shows the `file_open_command` template.
 */
export function EditorSettings() {
  const [choice, setChoice] = createSignal<string | null>(null)
  const [command, setCommand] = createSignal('')
  const [error, setError] = createSignal<string | null>(null)
  let savedCommand = ''

  onMount(() => void editors.load())

  createEffect(() => {
    let cancelled = false
    void (async () => {
      try {
        const [editorSetting, commandSetting] = await getSettings([
          SETTING_KEYS.editor,
          SETTING_KEYS.fileOpenCommand
        ])
        if (cancelled) {
          return
        }
        setChoice(editorSetting.value ?? null)
        savedCommand = commandSetting.value ?? ''
        setCommand(savedCommand)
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

  const detectedIds = () => new Set(editors.list?.detected.map((entry) => entry.id) ?? [])
  const autoName = () => {
    if (command().trim()) {
      return 'Custom command'
    }
    return editors.list?.detected[0]?.name ?? 'System default'
  }
  const options = (): ChoiceOption[] => [
    ...(editors.list?.known ?? []).map((entry) => ({
      value: entry.id,
      label: detectedIds().has(entry.id) ? entry.name : `${entry.name} (not found)`
    })),
    { value: SYSTEM, label: 'System default' },
    { value: CUSTOM, label: 'Custom command' }
  ]
  const label = () => {
    const current = choice()
    if (!current) {
      return `Auto (${autoName()})`
    }
    return options().find((option) => option.value === current)?.label ?? current
  }
  const showCommand = () => choice() === CUSTOM || (!choice() && command().trim().length > 0)

  async function saveChoice(next: string | null) {
    setError(null)
    const previous = choice()
    setChoice(next)
    try {
      if (next) {
        await putSetting(SETTING_KEYS.editor, next, false)
      } else {
        await deleteSetting(SETTING_KEYS.editor)
      }
      await editors.load()
    } catch (err: unknown) {
      setChoice(previous)
      setError(err instanceof Error ? err.message : 'Failed to save setting')
    }
  }

  async function saveCommand() {
    setError(null)
    const trimmed = command().trim()
    if (trimmed === savedCommand) {
      setCommand(trimmed)
      return
    }
    try {
      if (trimmed) {
        await putSetting(SETTING_KEYS.fileOpenCommand, trimmed, false)
      } else {
        await deleteSetting(SETTING_KEYS.fileOpenCommand)
      }
      savedCommand = trimmed
      setCommand(trimmed)
      await editors.load()
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : 'Failed to save setting')
    }
  }

  return (
    <section class={styles.section}>
      <h2 class={styles.sectionTitle}>Editor</h2>
      <p class={styles.sectionHint}>
        A click on a path in a reply or on an edit card opens it here. In a worktree session the
        editor opens the worktree's copy.
      </p>
      <div class={styles.card}>
        <div class={styles.row}>
          <div class={styles.copy}>
            <div class={styles.label}>Open paths in</div>
            <div class={styles.hint}>
              Auto uses the first editor found, in the order Zed, Cursor, VS Code.
            </div>
          </div>
          <div class={styles.control}>
            <ChoiceMenu
              label={label()}
              ariaLabel="Editor"
              value={choice() ?? ''}
              options={options()}
              defaultLabel={`Auto (${autoName()})`}
              align="end"
              triggerClassName={`${styles.input} ${styles.select}`}
              onSelect={(value) => void saveChoice(value)}
            />
            <button
              type="button"
              class={styles.stepReset}
              disabled={editors.loading}
              onClick={() => void editors.load(true)}
            >
              {editors.loading ? 'Scanning' : 'Rescan'}
            </button>
          </div>
        </div>
        <Show when={showCommand()}>
          <div class={styles.row}>
            <div class={styles.copy}>
              <div class={styles.label}>Custom command</div>
              <div class={styles.hint}>
                {`{file_path} is the absolute path and {line} is the line. Not run in a shell.`}
              </div>
            </div>
            <input
              class={`${styles.input} ${styles.control}`}
              spellcheck={false}
              aria-label="Custom open command"
              placeholder="zed {file_path}:{line}"
              value={command()}
              onInput={(event) => setCommand(event.currentTarget.value)}
              onBlur={() => void saveCommand()}
            />
          </div>
        </Show>
      </div>
      <Show when={error() ?? editors.error}>
        {(message) => <p class={styles.hint}>{message()}</p>}
      </Show>
    </section>
  )
}
