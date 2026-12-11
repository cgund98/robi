import { createSignal, type Accessor } from 'solid-js'

/**
 * The "then open the next dialog" checkboxes on the git dialogs. Each
 * remembers its last value on this machine, so it starts as the user left it.
 */
export type NextStep = 'commit.push' | 'squash.push' | 'push.openRequest'

const key = (step: NextStep) => `robi.nextStep.${step}`

export function readNextStep(step: NextStep): boolean {
  try {
    return localStorage.getItem(key(step)) === '1'
  } catch {
    return false
  }
}

export function writeNextStep(step: NextStep, value: boolean): void {
  try {
    localStorage.setItem(key(step), value ? '1' : '0')
  } catch {
    // A blocked storage backend only costs the remembered choice.
  }
}

/** A checkbox value that starts from, and writes back to, local storage. */
export function createNextStep(step: NextStep): [Accessor<boolean>, (value: boolean) => void] {
  const [value, setValue] = createSignal(readNextStep(step))
  return [
    value,
    (next: boolean) => {
      setValue(next)
      writeNextStep(step, next)
    }
  ]
}
