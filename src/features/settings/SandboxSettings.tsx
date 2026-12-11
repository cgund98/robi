import { createEffect, createSignal, For, onCleanup, Show } from 'solid-js'

import { deleteSetting, getSettings, putSetting, SETTING_KEYS } from '../../api/settings'
import styles from './Settings.module.css'

const NETWORKS = [
  { value: 'on', label: 'Sandboxed' },
  { value: 'off', label: 'Open' }
] as const

const MERGE_STRATEGIES = [
  { value: 'merge', label: 'Merge' },
  { value: 'squash', label: 'Squash' },
  { value: 'rebase', label: 'Rebase' }
] as const

const COMMIT_STYLES = [
  { value: 'stack', label: 'Stack' },
  { value: 'single', label: 'Single' }
] as const

const TRAILER = [
  { value: 'off', label: 'Off' },
  { value: 'on', label: 'On' }
] as const

const MECHANISMS = [
  { value: 'os', label: 'OS' },
  { value: 'container', label: 'Container' },
  { value: 'microvm', label: 'MicroVM' }
] as const

export function SandboxSettings() {
  const [mechanism, setMechanism] = createSignal('os')
  const [projectFiles, setProjectFiles] = createSignal(false)
  const [network, setNetwork] = createSignal('on')
  const [image, setImage] = createSignal('')
  const [microvmImage, setMicrovmImage] = createSignal('')
  const [runtime, setRuntime] = createSignal('')
  const [memoryMb, setMemoryMb] = createSignal('')
  const [cpus, setCpus] = createSignal('')
  const [pidsLimit, setPidsLimit] = createSignal('')
  const [readPaths, setReadPaths] = createSignal('')
  const [writePaths, setWritePaths] = createSignal('')
  const [pathEntries, setPathEntries] = createSignal('')
  const [hidden, setHidden] = createSignal('')
  const [idleDays, setIdleDays] = createSignal('')
  const [branchPattern, setBranchPattern] = createSignal('')
  const [mergeStrategy, setMergeStrategy] = createSignal('rebase')
  const [commitStyle, setCommitStyle] = createSignal('stack')
  const [coauthor, setCoauthor] = createSignal('off')
  const [prDraft, setPrDraft] = createSignal('off')
  const [ticketUrl, setTicketUrl] = createSignal('')
  const [pollSeconds, setPollSeconds] = createSignal('')
  const [error, setError] = createSignal<string | null>(null)
  const saved = {
    read: '',
    write: '',
    entries: '',
    hidden: '',
    image: '',
    microvmImage: '',
    runtime: '',
    memoryMb: '',
    cpus: '',
    pidsLimit: '',
    idleDays: '',
    branchPattern: '',
    ticketUrl: '',
    pollSeconds: ''
  }

  createEffect(() => {
    let cancelled = false
    void (async () => {
      try {
        const [
          mechanismSetting,
          projectFilesSetting,
          networkSetting,
          imageSetting,
          microvmImageSetting,
          runtimeSetting,
          memorySetting,
          cpusSetting,
          pidsSetting,
          readSetting,
          writeSetting,
          entriesSetting,
          hiddenSetting,
          idleSetting,
          strategySetting,
          patternSetting,
          styleSetting,
          trailerSetting,
          prDraftSetting,
          ticketSetting,
          pollSetting
        ] = await getSettings([
          SETTING_KEYS.sandboxMechanism,
          SETTING_KEYS.sandboxProjectFiles,
          SETTING_KEYS.sandboxNetwork,
          SETTING_KEYS.sandboxImage,
          SETTING_KEYS.sandboxMicrovmImage,
          SETTING_KEYS.sandboxRuntime,
          SETTING_KEYS.sandboxMemoryMb,
          SETTING_KEYS.sandboxCpus,
          SETTING_KEYS.sandboxPidsLimit,
          SETTING_KEYS.pathAllowRead,
          SETTING_KEYS.pathAllowWrite,
          SETTING_KEYS.pathEntries,
          SETTING_KEYS.pathDeny,
          SETTING_KEYS.worktreeIdleDays,
          SETTING_KEYS.worktreeMergeStrategy,
          SETTING_KEYS.worktreeBranchPattern,
          SETTING_KEYS.worktreeCommitStyle,
          SETTING_KEYS.commitCoauthorTrailer,
          SETTING_KEYS.changeRequestDraftDefault,
          SETTING_KEYS.changeRequestTicketUrl,
          SETTING_KEYS.changeRequestPollSeconds
        ])
        if (cancelled) {
          return
        }
        const nextImage = imageSetting.value ?? ''
        const nextMicrovmImage = microvmImageSetting.value ?? ''
        const nextRuntime = runtimeSetting.value ?? ''
        const nextMemory = memorySetting.value ?? ''
        const nextCpus = cpusSetting.value ?? ''
        const nextPids = pidsSetting.value ?? ''
        const nextRead = readSetting.value ?? ''
        const nextWrite = writeSetting.value ?? ''
        const nextEntries = entriesSetting.value ?? ''
        saved.image = nextImage
        saved.microvmImage = nextMicrovmImage
        saved.runtime = nextRuntime
        saved.memoryMb = nextMemory
        saved.cpus = nextCpus
        saved.pidsLimit = nextPids
        saved.read = nextRead
        saved.write = nextWrite
        saved.entries = nextEntries
        const nextHidden = hiddenSetting.value ?? ''
        saved.hidden = nextHidden
        const nextIdle = idleSetting.value ?? ''
        saved.idleDays = nextIdle
        setIdleDays(nextIdle)
        const nextPattern = patternSetting.value ?? ''
        saved.branchPattern = nextPattern
        setBranchPattern(nextPattern)
        const strategy = strategySetting.value
        setMergeStrategy(strategy === 'merge' || strategy === 'squash' ? strategy : 'rebase')
        setCommitStyle(styleSetting.value === 'single' ? 'single' : 'stack')
        setCoauthor(trailerSetting.value === 'on' ? 'on' : 'off')
        setPrDraft(prDraftSetting.value === 'on' ? 'on' : 'off')
        saved.ticketUrl = ticketSetting.value ?? ''
        setTicketUrl(saved.ticketUrl)
        saved.pollSeconds = pollSetting.value ?? ''
        setPollSeconds(saved.pollSeconds)
        setMechanism(
          mechanismSetting.value === 'container' || mechanismSetting.value === 'microvm'
            ? mechanismSetting.value
            : 'os'
        )
        setProjectFiles(projectFilesSetting.value === 'on')
        setNetwork(networkSetting.value === 'off' ? 'off' : 'on')
        setImage(nextImage)
        setMicrovmImage(nextMicrovmImage)
        setRuntime(nextRuntime)
        setMemoryMb(nextMemory)
        setCpus(nextCpus)
        setPidsLimit(nextPids)
        setReadPaths(nextRead)
        setWritePaths(nextWrite)
        setPathEntries(nextEntries)
        setHidden(nextHidden)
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

  async function saveText(
    key: string,
    value: string,
    savedKey: keyof typeof saved,
    restore: (value: string) => void
  ) {
    const trimmed = value.trim()
    if (trimmed === saved[savedKey]) {
      restore(trimmed)
      return
    }
    // An empty value is refused by the server for every one of these keys, so
    // it reverts to what is stored instead of clearing the key.
    if (trimmed.length === 0) {
      restore(saved[savedKey])
      return
    }
    setError(null)
    try {
      await putSetting(key, trimmed, false)
      saved[savedKey] = trimmed
      restore(trimmed)
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : 'Failed to save setting')
      restore(saved[savedKey])
    }
  }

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

  async function saveChoice(
    key: string,
    value: string,
    current: string,
    apply: (next: string) => void
  ) {
    if (value === current) {
      return
    }
    apply(value)
    setError(null)
    try {
      await putSetting(key, value, false)
    } catch (err: unknown) {
      apply(current)
      setError(err instanceof Error ? err.message : 'Failed to save setting')
    }
  }

  async function toggleProjectFiles() {
    const next = !projectFiles()
    setProjectFiles(next)
    setError(null)
    try {
      await putSetting(SETTING_KEYS.sandboxProjectFiles, next ? 'on' : 'off', false)
    } catch (err: unknown) {
      setProjectFiles(!next)
      setError(err instanceof Error ? err.message : 'Failed to save setting')
    }
  }

  return (
    <>
      <h1 class={styles.title}>Sandbox</h1>
      <p class={styles.lead}>
        Every command runs in a sandbox. The mechanism picks which one; the rest configures the
        container when that mechanism is selected.
      </p>
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>Mechanism</h2>
        <p class={styles.sectionHint}>
          `OS` uses Seatbelt on macOS and bubblewrap on Linux. `Container` runs the command in a
          gVisor container over the Docker API and needs a running daemon. `MicroVM` runs each
          session in a virtual machine with its own Docker; it needs a worktree session, and a root
          session is refused. This applies to new chats, and to a chat that has not run a sandboxed
          command yet: once a chat runs one, its sandbox is stored on the chat and this setting no
          longer moves it. Start a new chat to use a different one.
        </p>
        <div class={styles.card}>
          <SegmentRow
            label="Mechanism"
            hint="Neither replaces the other. `OS` stays the default. Applies to new chats."
            ariaLabel="Sandbox mechanism"
            options={MECHANISMS}
            value={mechanism()}
            onSelect={(next) =>
              void saveChoice(SETTING_KEYS.sandboxMechanism, next, mechanism(), setMechanism)
            }
          />
        </div>
      </section>
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>Paths</h2>
        <p class={styles.sectionHint}>
          Extra paths the next turn adds to the sandbox. One path per line. A path starting with ~/
          is your home directory.
        </p>
        <div class={styles.card}>
          <PathBlock
            label="Read paths"
            hint="Added to the read allow list of the OS sandbox. Container and microVM sessions ignore it."
            ariaLabel="Sandbox read paths"
            value={readPaths()}
            onInput={setReadPaths}
            onBlur={() =>
              void savePaths(SETTING_KEYS.pathAllowRead, readPaths(), 'read', setReadPaths)
            }
          />
          <PathBlock
            label="Write paths"
            hint="Added to the write allow list of the OS sandbox. Container and microVM sessions ignore it."
            ariaLabel="Sandbox write paths"
            value={writePaths()}
            onInput={setWritePaths}
            onBlur={() =>
              void savePaths(SETTING_KEYS.pathAllowWrite, writePaths(), 'write', setWritePaths)
            }
          />
          <PathBlock
            label="PATH entries"
            hint="Added to the OS sandbox PATH and read allow list, and to an unsandboxed command's PATH. Container and microVM sessions use their image's PATH."
            ariaLabel="PATH entries"
            value={pathEntries()}
            onInput={setPathEntries}
            onBlur={() =>
              void savePaths(SETTING_KEYS.pathEntries, pathEntries(), 'entries', setPathEntries)
            }
          />
          <PathBlock
            label="Denied paths"
            hint="Never readable or writable by the sandbox or the read tools, in every workspace. A path starting with / or ~/ is that file or folder, in every chat. Anything else is a pattern hidden like `.env`: `*.secret` or `application.properties` matches in any folder, `config/prod.yml` is from the workspace root, and `secrets/` hides a folder; a chat in its own worktree sees its own tree."
            ariaLabel="Sandbox denied paths"
            value={hidden()}
            onInput={setHidden}
            onBlur={() => void savePaths(SETTING_KEYS.pathDeny, hidden(), 'hidden', setHidden)}
          />
        </div>
      </section>
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>Container</h2>
        <p class={styles.sectionHint}>
          Used only when the mechanism is `Container`. A project may narrow these in
          `.robi/sandbox.toml` once project files are allowed; it cannot choose the mechanism.
        </p>
        <div class={styles.card}>
          <TextRow
            label="Image"
            hint="The image the container starts from, as `repo/name[:tag]`."
            ariaLabel="Sandbox image"
            placeholder="cgundlach13/robi-agent:0.1.0"
            value={image()}
            onInput={setImage}
            onBlur={() => void saveText(SETTING_KEYS.sandboxImage, image(), 'image', setImage)}
          />
          <TextRow
            label="Runtime"
            hint="A runtime name the daemon knows, such as `runsc` or `runc`."
            ariaLabel="Sandbox runtime"
            placeholder="runsc"
            value={runtime()}
            onInput={setRuntime}
            onBlur={() =>
              void saveText(SETTING_KEYS.sandboxRuntime, runtime(), 'runtime', setRuntime)
            }
          />
          <NumberRow
            label="Memory"
            hint="Size of the container's memory limit, in MiB. From 256 to 65536."
            ariaLabel="Sandbox memory in MiB"
            unit="MiB"
            value={memoryMb()}
            onInput={setMemoryMb}
            onBlur={() =>
              void saveText(SETTING_KEYS.sandboxMemoryMb, memoryMb(), 'memoryMb', setMemoryMb)
            }
          />
          <NumberRow
            label="CPUs"
            hint="Whole CPUs the container may use. From 1 to the machine's CPU count."
            ariaLabel="Sandbox CPUs"
            unit="cores"
            value={cpus()}
            onInput={setCpus}
            onBlur={() => void saveText(SETTING_KEYS.sandboxCpus, cpus(), 'cpus', setCpus)}
          />
          <NumberRow
            label="Process limit"
            hint="Most processes the container may run at once. From 64 to 8192."
            ariaLabel="Sandbox process limit"
            unit="pids"
            value={pidsLimit()}
            onInput={setPidsLimit}
            onBlur={() =>
              void saveText(SETTING_KEYS.sandboxPidsLimit, pidsLimit(), 'pidsLimit', setPidsLimit)
            }
          />
        </div>
      </section>
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>MicroVM</h2>
        <p class={styles.sectionHint}>
          Used only when the mechanism is `MicroVM`. Memory and CPUs come from the container
          settings above. A project may boot its own image, or a local `docker save` archive, with a
          `[microvm]` table in `.robi/sandbox.toml`.
        </p>
        <div class={styles.card}>
          <TextRow
            label="Image"
            hint="The registry image the VM boots, as `repo/name[:tag]`. It must run Docker."
            ariaLabel="MicroVM image"
            placeholder="robi/agent-docker:1"
            value={microvmImage()}
            onInput={setMicrovmImage}
            onBlur={() =>
              void saveText(
                SETTING_KEYS.sandboxMicrovmImage,
                microvmImage(),
                'microvmImage',
                setMicrovmImage
              )
            }
          />
        </div>
      </section>
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>Worktrees</h2>
        <p class={styles.sectionHint}>
          Sessions in a git repository can each get their own worktree and branch. A `[worktrees]`
          table in `.robi/sandbox.toml` adds the setup steps; without one a tree is made from the
          defaults. The new-chat toggle starts off.
        </p>
        <div class={styles.card}>
          <NumberRow
            label="Remove idle trees after"
            hint="A tree left idle this long is removed. Its chat and branch stay, uncommitted work is saved, and the next message makes it again. 0 keeps idle trees. Up to 365."
            ariaLabel="Days before an idle worktree is removed"
            unit="days"
            placeholder="14"
            value={idleDays()}
            onInput={setIdleDays}
            onBlur={() =>
              void saveText(SETTING_KEYS.worktreeIdleDays, idleDays(), 'idleDays', setIdleDays)
            }
          />
          <TextRow
            label="Branch name pattern"
            hint="A regular expression a branch name you type for a worktree must match in full, such as `(ENG|OPS)-\d+`. Checked when a chat is created and when its branch is renamed. Empty means no check. A repository's `branch_pattern` in `[worktrees]` overrides it."
            ariaLabel="Worktree branch name pattern"
            placeholder="No pattern"
            value={branchPattern()}
            onInput={setBranchPattern}
            onBlur={() =>
              // Empty clears the key, so no check applies. A pattern that does
              // not compile is refused by the server and stays in the field.
              void savePaths(
                SETTING_KEYS.worktreeBranchPattern,
                branchPattern(),
                'branchPattern',
                setBranchPattern
              )
            }
          />
          <SegmentRow
            label="Merge strategy"
            hint="What the merge dialog starts on. You can pick another for each merge."
            ariaLabel="Default merge strategy"
            options={MERGE_STRATEGIES}
            value={mergeStrategy()}
            onSelect={(next) =>
              void saveChoice(
                SETTING_KEYS.worktreeMergeStrategy,
                next,
                mergeStrategy(),
                setMergeStrategy
              )
            }
          />
          <SegmentRow
            label="Commit style"
            hint="Stack makes a new commit each time and squashes on demand. Single keeps one commit per branch: each commit folds into it. A repository's `commit_style` in `[worktrees]` overrides it."
            ariaLabel="Worktree commit style"
            options={COMMIT_STYLES}
            value={commitStyle()}
            onSelect={(next) =>
              void saveChoice(SETTING_KEYS.worktreeCommitStyle, next, commitStyle(), setCommitStyle)
            }
          />
          <SegmentRow
            label="Co-author trailer"
            hint="Adds `Co-authored-by: Robi` to the commits you make from the commit and squash dialogs."
            ariaLabel="Co-author trailer on commits"
            options={TRAILER}
            value={coauthor()}
            onSelect={(next) =>
              void saveChoice(SETTING_KEYS.commitCoauthorTrailer, next, coauthor(), setCoauthor)
            }
          />
          <SegmentRow
            label="Open pull requests as drafts"
            hint="What the Open pull request dialog starts on. You can change it for each one."
            ariaLabel="Open pull requests as drafts"
            options={TRAILER}
            value={prDraft()}
            onSelect={(next) =>
              void saveChoice(SETTING_KEYS.changeRequestDraftDefault, next, prDraft(), setPrDraft)
            }
          />
          <TextRow
            label="Ticket link"
            hint="A URL with `{key}` where a ticket key goes, such as `https://linear.app/acme/issue/{key}`. A drafted pull request links the key at the start of the branch name. Empty means no link."
            ariaLabel="Ticket link pattern"
            placeholder="No link"
            value={ticketUrl()}
            onInput={setTicketUrl}
            onBlur={() =>
              void savePaths(
                SETTING_KEYS.changeRequestTicketUrl,
                ticketUrl(),
                'ticketUrl',
                setTicketUrl
              )
            }
          />
          <NumberRow
            label="Check pull requests every"
            hint="How often robi asks GitHub whether an open pull request merged or closed, for chats used in the last day. 30 to 3600; 0 turns the check off. The token comes from `gh auth token`; robi stores none."
            ariaLabel="Seconds between pull request checks"
            unit="seconds"
            placeholder="300"
            value={pollSeconds()}
            onInput={setPollSeconds}
            onBlur={() =>
              void saveText(
                SETTING_KEYS.changeRequestPollSeconds,
                pollSeconds(),
                'pollSeconds',
                setPollSeconds
              )
            }
          />
        </div>
      </section>
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>Network</h2>
        <p class={styles.sectionHint}>
          `Sandboxed` gives the container no interface. A single command can still be approved for
          egress. `Open` gives every sandboxed command full outbound networking.
        </p>
        <div class={styles.card}>
          <SegmentRow
            label="Container network"
            hint="Machine-wide. A workspace file cannot change it, and `Open` means no approval card appears for egress, because there is nothing left to grant."
            ariaLabel="Sandbox network"
            options={NETWORKS}
            value={network()}
            onSelect={(next) =>
              void saveChoice(SETTING_KEYS.sandboxNetwork, next, network(), setNetwork)
            }
          />
        </div>
      </section>
      <section class={styles.section}>
        <h2 class={styles.sectionTitle}>Project files</h2>
        <p class={styles.sectionHint}>
          A workspace may ship `.robi/sandbox.toml` with an image, limits, services, and
          environment. Off by default: a cloned repository should not name the image its code runs
          in.
        </p>
        <div class={styles.card}>
          <div class={styles.row}>
            <div class={styles.copy}>
              <div class={styles.label}>Allow workspace sandbox file</div>
              <div class={styles.hint}>
                Applies to every workspace. The file can narrow this tab's values, and it can name
                services and environment that have no setting here.
              </div>
            </div>
            <button
              type="button"
              class={styles.switch}
              role="switch"
              aria-checked={projectFiles()}
              aria-label="Allow workspace sandbox file"
              onClick={() => void toggleProjectFiles()}
            >
              <span class={styles.knob} />
            </button>
          </div>
        </div>
      </section>
      <Show when={error()}>
        <p class={`${styles.status} ${styles.statusError}`}>{error()}</p>
      </Show>
    </>
  )
}

function SegmentRow(props: {
  label: string
  hint: string
  ariaLabel: string
  options: readonly { value: string; label: string }[]
  value: string
  onSelect: (value: string) => void
}) {
  return (
    <div class={styles.row}>
      <div class={styles.copy}>
        <div class={styles.label}>{props.label}</div>
        <div class={styles.hint}>{props.hint}</div>
      </div>
      <div class={styles.segments} role="group" aria-label={props.ariaLabel}>
        <For each={props.options}>
          {(option) => (
            <button
              type="button"
              class={`${styles.segment} ${props.value === option.value ? styles.segmentActive : ''}`}
              aria-pressed={props.value === option.value}
              onClick={() => props.onSelect(option.value)}
            >
              {option.label}
            </button>
          )}
        </For>
      </div>
    </div>
  )
}

function TextRow(props: {
  label: string
  hint: string
  ariaLabel: string
  placeholder: string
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
        class={`${styles.input} ${styles.control}`}
        spellcheck={false}
        aria-label={props.ariaLabel}
        placeholder={props.placeholder}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
        onBlur={() => props.onBlur()}
      />
    </div>
  )
}

function NumberRow(props: {
  label: string
  hint: string
  ariaLabel: string
  unit: string
  placeholder?: string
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
      <div class={`${styles.stepper} ${styles.control}`}>
        <input
          class={`${styles.input} ${styles.number}`}
          inputMode="numeric"
          aria-label={props.ariaLabel}
          placeholder={props.placeholder}
          value={props.value}
          onInput={(event) => props.onInput(event.currentTarget.value)}
          onBlur={() => props.onBlur()}
        />
        <span class={styles.stepValue}>{props.unit}</span>
      </div>
    </div>
  )
}

function PathBlock(props: {
  label: string
  hint: string
  ariaLabel: string
  value: string
  onInput: (value: string) => void
  onBlur: () => void
}) {
  return (
    <div class={styles.block}>
      <div class={styles.label}>{props.label}</div>
      <div class={styles.hint}>{props.hint}</div>
      <textarea
        class={styles.area}
        rows={4}
        spellcheck={false}
        aria-label={props.ariaLabel}
        value={props.value}
        onInput={(event) => props.onInput(event.currentTarget.value)}
        onBlur={() => props.onBlur()}
      />
    </div>
  )
}
