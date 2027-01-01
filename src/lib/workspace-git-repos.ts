import type { WorkspaceGitEntry, WorkspaceNestedRepo } from "@/lib/types"

const ACTIVE_REPO_STORAGE_PREFIX = "codeg:workspace:active-repo:"

function normalizeSlashes(path: string): string {
  return path.replace(/\\/g, "/").replace(/\/+$/, "")
}

export function getPathBasename(path: string): string {
  const normalized = normalizeSlashes(path.trim())
  if (!normalized) return path
  const idx = normalized.lastIndexOf("/")
  return idx >= 0 ? normalized.slice(idx + 1) : normalized
}

export interface ResolvedWorkspaceRepoPath {
  repo: WorkspaceNestedRepo
  /** Absolute path of the owning nested git repository. */
  repoPath: string
  /** Path relative to the owning nested repository root (empty string for repo root itself). */
  relPathInRepo: string
}

/**
 * Resolve a workspace-relative path (e.g. `"codeg/src/app.tsx"`) OR an absolute
 * path (e.g. `"/Users/violet/projects/coder/codeg/src/app.tsx"`) to the
 * owning direct child git repository when operating inside a multi-repo parent
 * folder.
 */
export function resolveRepoForWorkspacePath(
  rootPath: string,
  nestedRepos: readonly WorkspaceNestedRepo[],
  targetPath: string
): ResolvedWorkspaceRepoPath | null {
  if (nestedRepos.length === 0) return null
  const trimmed = targetPath.trim()
  if (!trimmed) return null

  const normalizedRoot = normalizeSlashes(rootPath)
  let relFromRoot = trimmed.replace(/\\/g, "/")

  // If caller passed an absolute path, strip either the workspace root prefix
  // or a matching repo's absolute path directly.
  if (relFromRoot.startsWith("/") || /^[a-zA-Z]:\//.test(relFromRoot)) {
    const normalizedTarget = normalizeSlashes(relFromRoot)
    const rootLower = normalizedRoot.toLowerCase()
    const targetLower = normalizedTarget.toLowerCase()
    if (
      normalizedRoot &&
      (targetLower === rootLower || targetLower.startsWith(`${rootLower}/`))
    ) {
      relFromRoot = normalizedTarget
        .slice(normalizedRoot.length)
        .replace(/^\/+/, "")
    } else {
      for (const repo of nestedRepos) {
        const repoAbs = normalizeSlashes(repo.abs_path)
        const repoLower = repoAbs.toLowerCase()
        if (
          targetLower === repoLower ||
          targetLower.startsWith(`${repoLower}/`)
        ) {
          const rest = normalizedTarget
            .slice(repoAbs.length)
            .replace(/^\/+/, "")
          return {
            repo,
            repoPath: repo.abs_path,
            relPathInRepo: rest,
          }
        }
      }
      return null
    }
  } else {
    relFromRoot = relFromRoot.replace(/^\.\//, "").replace(/^\/+/, "")
  }

  if (!relFromRoot || relFromRoot === ".") return null

  const slashIdx = relFromRoot.indexOf("/")
  const firstSegment =
    slashIdx === -1 ? relFromRoot : relFromRoot.slice(0, slashIdx)
  const rest = slashIdx === -1 ? "" : relFromRoot.slice(slashIdx + 1)

  const exact = nestedRepos.find((r) => r.rel_path === firstSegment)
  const matched =
    exact ??
    nestedRepos.find(
      (r) => r.rel_path.toLowerCase() === firstSegment.toLowerCase()
    )
  if (!matched) return null

  return {
    repo: matched,
    repoPath: matched.abs_path,
    relPathInRepo: rest,
  }
}

export interface NestedRepoGitEntry {
  /** Original path relative to the parent workspace root (e.g. `"codeg/src/a.ts"`). */
  workspacePath: string
  /** Path relative to the nested repository root (e.g. `"src/a.ts"`). */
  repoPath: string
  status: string
  additions: number
  deletions: number
}

export interface NestedRepoChangeGroup {
  repo: WorkspaceNestedRepo
  entries: NestedRepoGitEntry[]
  trackedCount: number
  untrackedCount: number
}

/**
 * Group workspace-level `WorkspaceGitEntry[]` (whose paths are prefixed with
 * `<rel_path>/`) by their owning direct child git repository.
 */
export function groupGitEntriesByRepo(
  nestedRepos: readonly WorkspaceNestedRepo[],
  entries: readonly WorkspaceGitEntry[]
): NestedRepoChangeGroup[] {
  const buckets = new Map<string, NestedRepoGitEntry[]>()
  const lowerKeyToRel = new Map<string, string>()
  for (const repo of nestedRepos) {
    buckets.set(repo.rel_path, [])
    lowerKeyToRel.set(repo.rel_path.toLowerCase(), repo.rel_path)
  }

  for (const entry of entries) {
    const normalized = entry.path.replace(/\\/g, "/").replace(/^\/+/, "")
    const slashIdx = normalized.indexOf("/")
    if (slashIdx <= 0) continue
    const rel = normalized.slice(0, slashIdx)
    const subPath = normalized.slice(slashIdx + 1)
    if (!subPath) continue
    const canonicalRel = buckets.has(rel)
      ? rel
      : lowerKeyToRel.get(rel.toLowerCase())
    const bucket = canonicalRel ? buckets.get(canonicalRel) : undefined
    if (!bucket) continue
    bucket.push({
      workspacePath: normalized,
      repoPath: subPath,
      status: entry.status,
      additions: entry.additions,
      deletions: entry.deletions,
    })
  }

  return nestedRepos.map((repo) => {
    const repoEntries = buckets.get(repo.rel_path) ?? []
    let trackedCount = 0
    let untrackedCount = 0
    for (const item of repoEntries) {
      if (item.status === "??") {
        untrackedCount += 1
      } else {
        trackedCount += 1
      }
    }
    return {
      repo,
      entries: repoEntries,
      trackedCount,
      untrackedCount,
    }
  })
}

export function getStoredActiveRepoRelPath(
  rootPath: string | null | undefined,
  repos: readonly WorkspaceNestedRepo[]
): string | null {
  if (!rootPath || repos.length === 0) return null
  try {
    const stored = window.localStorage.getItem(
      `${ACTIVE_REPO_STORAGE_PREFIX}${normalizeSlashes(rootPath)}`
    )
    if (stored && repos.some((r) => r.rel_path === stored)) {
      return stored
    }
  } catch {
    // ignore storage errors
  }
  return repos[0]?.rel_path ?? null
}

export function setStoredActiveRepoRelPath(
  rootPath: string | null | undefined,
  relPath: string
): void {
  if (!rootPath || !relPath) return
  try {
    window.localStorage.setItem(
      `${ACTIVE_REPO_STORAGE_PREFIX}${normalizeSlashes(rootPath)}`,
      relPath
    )
  } catch {
    // ignore storage errors
  }
}

export function repoPathWindowKeySuffix(repoPath?: string | null): string {
  const trimmed = repoPath?.trim()
  if (!trimmed) return ""
  let hash = 0x811c9dc5
  for (let i = 0; i < trimmed.length; i += 1) {
    hash ^= trimmed.charCodeAt(i)
    hash = Math.imul(hash, 0x01000193)
  }
  return `-${(hash >>> 0).toString(16).padStart(8, "0")}`
}

const nestedReposCache = new Map<string, WorkspaceNestedRepo[]>()

export function setCachedWorkspaceNestedRepos(
  rootPath: string,
  repos: readonly WorkspaceNestedRepo[]
): void {
  const key = normalizeSlashes(rootPath)
  if (!key) return
  if (repos.length === 0) {
    nestedReposCache.delete(key)
  } else {
    nestedReposCache.set(key, [...repos])
  }
}

export function getCachedWorkspaceNestedRepos(
  rootPath: string
): WorkspaceNestedRepo[] {
  const key = normalizeSlashes(rootPath)
  if (!key) return []
  return nestedReposCache.get(key) ?? []
}

/**
 * Resolve an optional `?repoPath=` URL query parameter against the loaded
 * workspace `folderPath`. Rejects traversal segments (`..`) and paths outside
 * `folderPath` (direct child depth 1) by falling back to `folderPath`.
 */
export function resolveScopedWindowRepoPath(
  folderPath: string,
  requestedRepoPath: string | null | undefined
): string {
  const trimmed = requestedRepoPath?.trim()
  if (!trimmed) return folderPath
  const normalizedFolder = normalizeSlashes(folderPath)
  const normalizedTarget = normalizeSlashes(trimmed)
  if (!normalizedFolder || !normalizedTarget) return folderPath
  const segments = normalizedTarget.split("/")
  if (segments.includes("..")) return folderPath
  if (normalizedTarget.toLowerCase() === normalizedFolder.toLowerCase()) {
    return folderPath
  }
  const prefix = `${normalizedFolder.toLowerCase()}/`
  if (!normalizedTarget.toLowerCase().startsWith(prefix)) {
    return folderPath
  }
  const rest = normalizedTarget.slice(normalizedFolder.length + 1)
  // Depth-1 direct child only (no nested slashes, no hidden dot-directories).
  if (!rest || rest.includes("/") || rest.startsWith(".")) {
    return folderPath
  }
  return trimmed
}
