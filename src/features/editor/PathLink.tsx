import { onMount, Show, type JSX } from 'solid-js'

import { editors, openLabel } from '../../state/editorStore'
import { workspaces } from '../../state/workspaceStore'
import { openPath, reporting } from './open'
import { pathKind } from './pathResolver'
import { isMarkdownPath, showPreview } from './preview'
import type { PathCandidate } from './pathLinks'
import styles from './PathLink.module.css'

/**
 * A path from a reply. It is a link only once the API says the path exists in
 * the session's root; until then, and when it does not, it is the plain text.
 *
 * A click opens a markdown file in the in-app preview, and anything else in the
 * resolved editor, at the line when the reply gave one. There is no menu: the
 * edit card's path menu is where the other editors live.
 */
export function PathLink(props: {
  candidate: PathCandidate
  sessionId: string | null
  children: JSX.Element
}) {
  onMount(() => editors.ensure())

  const kind = () => {
    const workspaceId = workspaces.activeWorkspaceId
    return workspaceId ? pathKind(workspaceId, props.sessionId, props.candidate.path) : undefined
  }
  const previews = () => kind() === 'file' && isMarkdownPath(props.candidate.path)
  const label = () =>
    props.candidate.line ? `${props.candidate.path}:${props.candidate.line}` : props.candidate.path

  return (
    <Show when={kind() === 'file' || kind() === 'dir'} fallback={props.children}>
      <a
        class={styles.link}
        href="#"
        title={previews() ? `Preview ${label()}` : `${openLabel()}: ${label()}`}
        data-path-link=""
        onClick={(event) => {
          event.preventDefault()
          const ref = {
            sessionId: props.sessionId,
            path: props.candidate.path,
            line: props.candidate.line
          }
          if (previews()) {
            showPreview(ref)
            return
          }
          reporting(() => openPath(ref), props.sessionId)
        }}
      >
        {props.children}
      </a>
    </Show>
  )
}
