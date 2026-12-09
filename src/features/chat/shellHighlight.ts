import type { HighlighterCore } from 'shiki/core'

/** One colored piece of a command line. No `color` means the card's own `--code-ink`. */
export type ShellToken = { content: string; color?: string }

const THEME = 'vitesse-dark'
const LANG = 'shellscript'

/** Longer commands stay plain: a pasted script is not worth tokenizing on the main thread. */
export const MAX_HIGHLIGHT_LENGTH = 20_000

const CACHE_LIMIT = 500

let loading: Promise<HighlighterCore> | null = null
const cache = new Map<string, ShellToken[][]>()

/**
 * The highlighter, built once on first use. Every piece is a dynamic import, so
 * shiki, the shell grammar, and the theme are a separate chunk that loads when the
 * first shell card renders, not with the app.
 */
function highlighter(): Promise<HighlighterCore> {
  loading ??= (async () => {
    const [{ createHighlighterCore }, { createJavaScriptRegexEngine }, lang, theme] =
      await Promise.all([
        import('shiki/core'),
        import('shiki/engine/javascript'),
        import('shiki/langs/shellscript.mjs'),
        import('shiki/themes/vitesse-dark.mjs')
      ])
    return createHighlighterCore({
      langs: [lang.default],
      themes: [theme.default],
      engine: createJavaScriptRegexEngine()
    })
  })().catch((error: unknown) => {
    loading = null
    throw error
  })
  return loading
}

/** Tokens already computed for this command, for a synchronous first render. */
export function cachedShellTokens(command: string): ShellToken[][] | undefined {
  return cache.get(command)
}

/**
 * The command as colored lines, or null when it stays plain: too long, or the
 * highlighter failed to load. Results are cached by command text, so a transcript
 * refresh or a remounted card does not tokenize again.
 */
export async function highlightShell(command: string): Promise<ShellToken[][] | null> {
  const hit = cache.get(command)
  if (hit) {
    return hit
  }
  if (!command || command.length > MAX_HIGHLIGHT_LENGTH) {
    return null
  }
  let core: HighlighterCore
  try {
    core = await highlighter()
  } catch {
    return null
  }
  const fg = core.getTheme(THEME).fg.toLowerCase()
  const lines = core.codeToTokensBase(command, { lang: LANG, theme: THEME }).map((line) =>
    line.map((token) => {
      const color = token.color?.toLowerCase()
      return color && color !== fg
        ? { content: token.content, color: token.color }
        : { content: token.content }
    })
  )
  if (cache.size >= CACHE_LIMIT) {
    const oldest = cache.keys().next().value
    if (oldest !== undefined) {
      cache.delete(oldest)
    }
  }
  cache.set(command, lines)
  return lines
}
