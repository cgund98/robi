import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../api/editors', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/editors')>()),
  listEditors: vi.fn().mockResolvedValue({
    known: [{ id: 'zed', name: 'Zed' }],
    detected: [{ id: 'zed', name: 'Zed' }],
    resolved: { id: 'zed', name: 'Zed' }
  }),
  openInEditor: vi.fn().mockResolvedValue(undefined),
  resolvePaths: vi.fn(async (_workspace: string, _session: string | null, paths: string[]) =>
    paths.map((path) =>
      path === 'src/main.rs' || path === '.robi/plans/x/PLAN.md' ? 'file' : 'missing'
    )
  )
}))

vi.mock('../../api/workspaces', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/workspaces')>()),
  readWorkspaceFile: vi.fn().mockResolvedValue('# The plan\n\nShip it.\n')
}))

import { openInEditor, resolvePaths } from '../../api/editors'
import { readWorkspaceFile } from '../../api/workspaces'
import { editors } from '../../state/editorStore'
import { patchWorkspaces } from '../../state/workspaceStore'
import { AssistantMarkdown } from '../chat/AssistantMarkdown'
import { FilePreview } from './FilePreview'
import { resetPathResolver } from './pathResolver'
import { closePreview } from './preview'

const mounted: (() => void)[] = []

function mount(view: () => unknown) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(render(view as never, container))
  return container
}

async function settle() {
  await new Promise((resolve) => setTimeout(resolve, 60))
  for (let i = 0; i < 10; i += 1) {
    await Promise.resolve()
  }
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  resetPathResolver()
  closePreview()
  vi.mocked(resolvePaths).mockClear()
  vi.mocked(openInEditor).mockClear()
})

describe('path links in a reply', () => {
  it('links a path that exists and leaves one that does not as text', async () => {
    patchWorkspaces({ activeWorkspaceId: 'w1' })
    const container = mount(() => (
      <AssistantMarkdown text="Edit `src/main.rs:12` and and/or here." sessionId="s1" linkPaths />
    ))
    await settle()
    expect(resolvePaths).toHaveBeenCalledTimes(1)
    expect(vi.mocked(resolvePaths).mock.calls[0]).toEqual(['w1', 's1', ['src/main.rs', 'and/or']])
    const links = container.querySelectorAll<HTMLAnchorElement>('[data-path-link]')
    expect(links).toHaveLength(1)
    expect(links[0].textContent).toBe('src/main.rs:12')
    expect(container.textContent).toContain('and/or')

    links[0].click()
    await settle()
    expect(openInEditor).toHaveBeenCalledWith({
      workspaceId: 'w1',
      sessionId: 's1',
      path: 'src/main.rs',
      line: 12,
      editor: undefined
    })
  })

  it('asks nothing while the reply is streaming', async () => {
    patchWorkspaces({ activeWorkspaceId: 'w1' })
    const container = mount(() => (
      <AssistantMarkdown text="See src/main.rs" sessionId="s1" linkPaths={false} />
    ))
    await settle()
    expect(resolvePaths).not.toHaveBeenCalled()
    expect(container.querySelector('[data-path-link]')).toBeNull()
    expect(container.textContent).toContain('src/main.rs')
  })

  it('opens a markdown file in the preview, with an Open in editor button', async () => {
    patchWorkspaces({ activeWorkspaceId: 'w1' })
    await editors.load()
    const container = mount(() => (
      <>
        <AssistantMarkdown text="Read .robi/plans/x/PLAN.md:3" sessionId="s1" linkPaths />
        <FilePreview />
      </>
    ))
    await settle()
    const link = container.querySelector<HTMLAnchorElement>('[data-path-link]')!
    link.click()
    await settle()
    expect(openInEditor).not.toHaveBeenCalled()
    expect(readWorkspaceFile).toHaveBeenCalledWith('w1', '.robi/plans/x/PLAN.md', 's1')
    const panel = document.querySelector<HTMLElement>('[data-testid="file-preview"]')!
    expect(panel.querySelector('h1')?.textContent).toBe('The plan')
    const open = panel.querySelector<HTMLButtonElement>('[data-testid="file-preview-open"]')!
    expect(open.textContent).toBe('Open in Zed')
    open.click()
    await settle()
    expect(openInEditor).toHaveBeenCalledWith({
      workspaceId: 'w1',
      sessionId: 's1',
      path: '.robi/plans/x/PLAN.md',
      line: 3,
      editor: undefined
    })
  })
})
