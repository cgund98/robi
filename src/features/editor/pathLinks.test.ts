import { describe, expect, it } from 'vitest'

import {
  codeCandidate,
  decodeHref,
  encodeHref,
  isCandidate,
  relativeLinkCandidate,
  remarkPathLinks,
  splitPaths
} from './pathLinks'

function candidates(text: string) {
  return splitPaths(text)
    .filter((piece) => piece.candidate)
    .map((piece) => ({ text: piece.text, ...piece.candidate }))
}

describe('isCandidate', () => {
  it('takes relative, nested, absolute, and bare file names', () => {
    for (const path of ['./robi/plans', '../x', 'src/main.rs', '/Users/a/b', 'Cargo.toml']) {
      expect(isCandidate(path), path).toBe(true)
    }
  })

  it('refuses words, versions, and a lone slash', () => {
    for (const path of ['hello', '1.2.3', '/', 'v1.2', '/usr']) {
      expect(isCandidate(path), path).toBe(false)
    }
  })
})

describe('splitPaths', () => {
  it('finds paths in prose and keeps the text around them', () => {
    const pieces = splitPaths('Edit ./robi/plans and src/api/sessions.ts:42 now.')
    expect(pieces.map((piece) => piece.text).join('')).toBe(
      'Edit ./robi/plans and src/api/sessions.ts:42 now.'
    )
    expect(candidates('Edit ./robi/plans and src/api/sessions.ts:42 now.')).toEqual([
      { text: './robi/plans', path: './robi/plans' },
      { text: 'src/api/sessions.ts:42', path: 'src/api/sessions.ts', line: 42 }
    ])
  })

  it('reads each line suffix', () => {
    expect(candidates('a/b.rs:12:4')).toEqual([{ text: 'a/b.rs:12:4', path: 'a/b.rs', line: 12 }])
    expect(candidates('a/b.rs:12-20')).toEqual([{ text: 'a/b.rs:12-20', path: 'a/b.rs', line: 12 }])
    expect(candidates('a/b.rs#L7')).toEqual([{ text: 'a/b.rs#L7', path: 'a/b.rs', line: 7 }])
  })

  it('trims a full stop and leaves brackets and commas outside', () => {
    expect(candidates('See (src/main.rs), then Cargo.toml.')).toEqual([
      { text: 'src/main.rs', path: 'src/main.rs' },
      { text: 'Cargo.toml', path: 'Cargo.toml' }
    ])
  })

  it('leaves URLs, emails, and ~ paths alone', () => {
    expect(candidates('https://example.com/a/b.html and me@example.com')).toEqual([])
    expect(candidates('~/notes/today.md')).toEqual([])
  })
})

describe('codeCandidate', () => {
  it('takes a span that is one path and refuses one that is not', () => {
    expect(codeCandidate('src/lib.rs:3')).toEqual({ path: 'src/lib.rs', line: 3 })
    expect(codeCandidate('cargo test -p robi')).toBeNull()
  })
})

describe('hrefs', () => {
  it('round-trips a path and its line', () => {
    const href = encodeHref({ path: 'src/a b.rs', line: 9 })
    expect(decodeHref(href)).toEqual({ path: 'src/a b.rs', line: 9 })
    expect(decodeHref('https://x')).toBeNull()
  })

  it('reads a relative markdown link', () => {
    expect(relativeLinkCandidate('src/main.rs#L4')).toEqual({ path: 'src/main.rs', line: 4 })
    expect(relativeLinkCandidate('docs/a.md')).toEqual({ path: 'docs/a.md' })
    expect(relativeLinkCandidate('https://x/y')).toBeNull()
  })
})

describe('remarkPathLinks', () => {
  it('links text and inline code but not code blocks or links', () => {
    const tree = {
      type: 'root',
      children: [
        {
          type: 'paragraph',
          children: [
            { type: 'text', value: 'Open src/main.rs or ' },
            { type: 'inlineCode', value: './robi/plans' },
            { type: 'link', url: 'x', children: [{ type: 'text', value: 'a/b.rs' }] }
          ]
        },
        { type: 'code', value: 'src/main.rs' }
      ]
    }
    remarkPathLinks()(tree)
    const paragraph = tree.children[0] as { children: { type: string; url?: string }[] }
    expect(paragraph.children.map((node) => node.type)).toEqual([
      'text',
      'link',
      'text',
      'link',
      'link'
    ])
    expect(paragraph.children[1].url).toBe('robi-path:src%2Fmain.rs')
    expect(paragraph.children[4].url).toBe('x')
    expect(tree.children[1]).toEqual({ type: 'code', value: 'src/main.rs' })
  })
})
