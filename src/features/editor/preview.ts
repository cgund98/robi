import { createSignal } from 'solid-js'

/** A file shown in the in-app preview. */
export type Preview = {
  /** Root-relative, as the link or card named it. */
  path: string
  /** The session whose root the path is read from. */
  sessionId: string | null
  /** 1-based line to scroll to, and to open the editor at. */
  line?: number
}

const [current, setCurrent] = createSignal<Preview | null>(null)

/** The file the preview shows, or null when it is closed. One preview at a time. */
export const preview = current

export function showPreview(next: Preview): void {
  setCurrent(next)
}

export function closePreview(): void {
  setCurrent(null)
}

/** A markdown file: rendered in the preview instead of opened in the editor. */
export function isMarkdownPath(path: string): boolean {
  return /\.(md|markdown)$/i.test(path.replace(/[#?].*$/, ''))
}
