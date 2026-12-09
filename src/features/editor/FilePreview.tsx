import { Dialog } from '@kobalte/core/dialog'
import { createEffect, createSignal, onCleanup, Show } from 'solid-js'

import { readWorkspaceFile } from '../../api/workspaces'
import { openLabel } from '../../state/editorStore'
import { workspaces } from '../../state/workspaceStore'
import { AssistantMarkdown } from '../chat/AssistantMarkdown'
import { openPath } from './open'
import { closePreview, isMarkdownPath, preview, showPreview } from './preview'
import styles from './FilePeek.module.css'

/**
 * The in-app preview of one file, mounted once in the chat shell.
 *
 * A markdown file is rendered, so a plan or a spec reads like a page; a
 * relative link to another markdown file opens that one here. Any other file
 * is plain text. The file is read as it is now, through `GET
 * /workspaces/{id}/file`, in the session's root: its worktree while that is on
 * disk, else the main checkout. **Open in <editor>** hands the same path, at
 * the same line, to the editor.
 */
export function FilePreview() {
  const [text, setText] = createSignal<string | null>(null)
  const [failed, setFailed] = createSignal<string | null>(null)
  const [openError, setOpenError] = createSignal<string | null>(null)
  let body: HTMLDivElement | undefined

  createEffect(() => {
    const shown = preview()
    setText(null)
    setFailed(null)
    setOpenError(null)
    if (!shown) {
      return
    }
    const workspaceId = workspaces.activeWorkspaceId
    if (!workspaceId) {
      setFailed('Open a workspace to see this file.')
      return
    }
    let cancelled = false
    void readWorkspaceFile(workspaceId, shown.path, shown.sessionId)
      .then((content) => {
        if (!cancelled) {
          setText(content)
          requestAnimationFrame(() => scrollToLine(body, shown.line))
        }
      })
      .catch((err: unknown) => {
        if (!cancelled) {
          setFailed(err instanceof Error ? err.message : 'Could not read this file.')
        }
      })
    onCleanup(() => {
      cancelled = true
    })
  })

  const markdown = () => {
    const shown = preview()
    return shown ? isMarkdownPath(shown.path) : false
  }

  const openInEditor = () => {
    const shown = preview()
    if (!shown) {
      return
    }
    setOpenError(null)
    void openPath({ sessionId: shown.sessionId, path: shown.path, line: shown.line }).catch(
      (err: unknown) => setOpenError(err instanceof Error ? err.message : 'Failed to open')
    )
  }

  return (
    <Show when={preview()}>
      {(shown) => (
        <Dialog
          open
          onOpenChange={(next) => {
            if (!next) {
              closePreview()
            }
          }}
        >
          <Dialog.Portal>
            <Dialog.Overlay class={styles.overlay} />
            <Dialog.Content class={styles.panel} data-testid="file-preview">
              <div class={styles.head}>
                <Dialog.Title class={styles.title}>{shown().path}</Dialog.Title>
                <button
                  type="button"
                  class={styles.open}
                  data-testid="file-preview-open"
                  onClick={openInEditor}
                >
                  {openLabel()}
                </button>
                <Dialog.CloseButton class={styles.close}>Close</Dialog.CloseButton>
              </div>
              <Show when={openError()}>
                {(message) => <p class={styles.openError}>{message()}</p>}
              </Show>
              <Show
                when={text() !== null}
                fallback={<p class={styles.message}>{failed() ?? 'Loading…'}</p>}
              >
                <Show when={markdown()} fallback={<pre class={styles.body}>{text()}</pre>}>
                  <div class={styles.page} ref={body}>
                    <AssistantMarkdown
                      text={text() ?? ''}
                      document
                      docPath={shown().path}
                      onDocLink={(path) => showPreview({ path, sessionId: shown().sessionId })}
                    />
                  </div>
                </Show>
              </Show>
            </Dialog.Content>
          </Dialog.Portal>
        </Dialog>
      )}
    </Show>
  )
}

/** Bring the block that holds `line` into view. Document mode stamps each block's lines. */
function scrollToLine(body: HTMLElement | undefined, line: number | undefined) {
  if (!body || !line) {
    return
  }
  let target: HTMLElement | null = null
  for (const block of body.querySelectorAll<HTMLElement>('[data-md-lines]')) {
    const start = Number(block.dataset.mdLines?.split('-')[0])
    if (Number.isFinite(start) && start <= line) {
      target = block
    }
  }
  target?.scrollIntoView?.({ block: 'start' })
}
