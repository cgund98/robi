import { beforeEach, describe, expect, it } from 'vitest'

import { patchSidebar, readStoredCollapsed, sidebar, writeStoredCollapsed } from './sidebarStore'

beforeEach(() => {
  localStorage.clear()
  patchSidebar({ collapsed: false })
})

describe('sidebar collapse', () => {
  it('starts open when nothing is stored', () => {
    expect(readStoredCollapsed()).toBe(false)
  })

  it('reads a stored collapse', () => {
    writeStoredCollapsed(true)
    expect(readStoredCollapsed()).toBe(true)
  })

  it('toggles and stores the new value', () => {
    sidebar.toggle()
    expect(sidebar.collapsed).toBe(true)
    expect(readStoredCollapsed()).toBe(true)
    sidebar.toggle()
    expect(sidebar.collapsed).toBe(false)
    expect(readStoredCollapsed()).toBe(false)
  })
})
