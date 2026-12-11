import { render } from 'solid-js/web'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('../../api/worktrees', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../api/worktrees')>()),
  previewMerge: vi.fn(),
  changeWorktreeBase: vi.fn()
}))

import { changeWorktreeBase, previewMerge, type MergePreview } from '../../api/worktrees'
import { ChangeBaseDialog } from './ChangeBaseDialog'

const mounted: (() => void)[] = []

async function settle() {
  for (let i = 0; i < 10; i += 1) {
    await Promise.resolve()
  }
}

function field<T extends HTMLElement>(id: string): T {
  return document.querySelector<T>(`[data-testid="${id}"]`)!
}

function mount(props: { onClose?: () => void; onChanged?: () => void } = {}) {
  const container = document.createElement('div')
  document.body.appendChild(container)
  mounted.push(
    render(
      () => (
        <ChangeBaseDialog
          sessionId="s1"
          base="feat/login"
          onClose={props.onClose ?? (() => {})}
          onChanged={props.onChanged ?? (() => {})}
        />
      ),
      container
    )
  )
}

afterEach(() => {
  mounted.splice(0).forEach((dispose) => dispose())
  document.body.innerHTML = ''
  vi.mocked(changeWorktreeBase).mockReset()
  vi.mocked(previewMerge).mockReset()
})

const preview = {
  host_branch: 'main',
  branches: [{ name: 'main' }, { name: 'develop' }]
} as unknown as MergePreview

describe('ChangeBaseDialog', () => {
  it("starts on the main checkout's branch and rebases onto it", async () => {
    vi.mocked(previewMerge).mockResolvedValue(preview)
    vi.mocked(changeWorktreeBase).mockResolvedValue({} as never)
    const onChanged = vi.fn()
    const onClose = vi.fn()
    mount({ onChanged, onClose })
    await settle()
    const input = field<HTMLInputElement>('change-base-input')
    expect(input.value).toBe('main')
    expect(document.body.textContent).toContain('feat/login')
    field<HTMLButtonElement>('change-base-submit').click()
    await settle()
    expect(changeWorktreeBase).toHaveBeenCalledWith('s1', 'main')
    expect(onChanged).toHaveBeenCalled()
    expect(onClose).toHaveBeenCalled()
  })

  it('shows the refusal and stays open', async () => {
    vi.mocked(previewMerge).mockResolvedValue(preview)
    vi.mocked(changeWorktreeBase).mockRejectedValue(new Error('nope is not a branch'))
    const onClose = vi.fn()
    mount({ onClose })
    await settle()
    const input = field<HTMLInputElement>('change-base-input')
    input.value = 'nope'
    input.dispatchEvent(new InputEvent('input', { bubbles: true }))
    field<HTMLButtonElement>('change-base-submit').click()
    await settle()
    expect(changeWorktreeBase).toHaveBeenCalledWith('s1', 'nope')
    expect(document.querySelector('[role="alert"]')?.textContent).toContain('not a branch')
    expect(onClose).not.toHaveBeenCalled()
  })
})
