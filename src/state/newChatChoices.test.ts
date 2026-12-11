import { afterEach, describe, expect, it } from 'vitest'

import { readNewChatChoices, writeNewChatChoices } from './newChatChoices'

afterEach(() => localStorage.clear())

describe('the remembered new-chat choices', () => {
  it('defaults to the workspace root and the Default sandbox', () => {
    expect(readNewChatChoices('w')).toEqual({ worktree: false, sandbox: 'default' })
    expect(readNewChatChoices(null)).toEqual({ worktree: false, sandbox: 'default' })
  })

  it('keeps each workspace apart', () => {
    writeNewChatChoices('a', { worktree: true, sandbox: 'container' })
    writeNewChatChoices('b', { sandbox: 'os' })
    expect(readNewChatChoices('a')).toEqual({ worktree: true, sandbox: 'container' })
    expect(readNewChatChoices('b')).toEqual({ worktree: false, sandbox: 'os' })
  })

  it('writes nothing without a workspace', () => {
    writeNewChatChoices(null, { worktree: true })
    expect(localStorage.length).toBe(0)
  })

  it('ignores a damaged or unknown record', () => {
    localStorage.setItem('robi.newChat.w', '{not json')
    expect(readNewChatChoices('w')).toEqual({ worktree: false, sandbox: 'default' })
    localStorage.setItem('robi.newChat.w', JSON.stringify({ worktree: 'yes', sandbox: 'vm' }))
    expect(readNewChatChoices('w')).toEqual({ worktree: false, sandbox: 'default' })
  })

  it('brings the worktree with a stored MicroVM', () => {
    localStorage.setItem('robi.newChat.w', JSON.stringify({ worktree: false, sandbox: 'microvm' }))
    expect(readNewChatChoices('w')).toEqual({ worktree: true, sandbox: 'microvm' })
  })
})
