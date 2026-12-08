type WorkspaceRow = { name: string; root: string }

/**
 * Case-insensitive match on a workspace's name or root path. An empty query
 * matches all.
 *
 * The root is searchable because two workspaces can share a name, and the root
 * is what tells them apart.
 */
export function filterWorkspaces<T extends WorkspaceRow>(list: T[], query: string): T[] {
  const needle = query.trim().toLowerCase()
  if (!needle) {
    return list
  }
  return list.filter(
    (workspace) =>
      workspace.name.toLowerCase().includes(needle) || workspace.root.toLowerCase().includes(needle)
  )
}
