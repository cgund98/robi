const LABELS: Record<string, string> = {
  os: 'OS',
  container: 'Container',
  microvm: 'MicroVM'
}

/** The sandbox's name for display, or `Default` while the chat has no value. */
export function sandboxLabel(mechanism: string | null): string {
  return mechanism ? (LABELS[mechanism] ?? mechanism) : 'Default'
}

/** Where a chat's sandbox came from, as a clause. */
export function sandboxOrigin(mechanism: string | null, source: string): string {
  if (source === 'override') {
    return 'chosen when this chat was created'
  }
  if (mechanism) {
    return 'from the settings or sandbox.toml when this chat first ran a command'
  }
  return 'the first sandboxed command decides, from the settings and sandbox.toml'
}
