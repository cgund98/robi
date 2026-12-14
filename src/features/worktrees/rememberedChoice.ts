import { createSignal, type Accessor } from 'solid-js'

function read(key: string): boolean {
  try {
    return localStorage.getItem(key) === '1'
  } catch {
    return false
  }
}

function write(key: string, value: boolean): void {
  try {
    localStorage.setItem(key, value ? '1' : '0')
  } catch {
    // A blocked storage backend only costs the remembered choice.
  }
}

/**
 * A checkbox value kept under `key` in local storage, so it starts as the user
 * left it on this machine. Off the first time.
 */
export function createRememberedChoice(key: string): [Accessor<boolean>, (value: boolean) => void] {
  const [value, setValue] = createSignal(read(key))
  return [
    value,
    (next: boolean) => {
      setValue(next)
      write(key, next)
    }
  ]
}
