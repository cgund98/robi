import type { Accessor } from 'solid-js'

import { createRememberedChoice } from './rememberedChoice'

/**
 * The "then open the next dialog" checkboxes on the git dialogs. Each
 * remembers its last value on this machine, so it starts as the user left it.
 */
export type NextStep = 'commit.push' | 'squash.push' | 'push.openRequest'

/** A checkbox value that starts from, and writes back to, local storage. */
export function createNextStep(step: NextStep): [Accessor<boolean>, (value: boolean) => void] {
  return createRememberedChoice(`robi.nextStep.${step}`)
}
