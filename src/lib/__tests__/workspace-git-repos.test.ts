import { describe, expect, it } from "vitest"
import { buildFileTabId, parseFileTabId } from "@/lib/file-tab-id"
import {
  getPathBasename,
  groupGitEntriesByRepo,
  repoPathWindowKeySuffix,
  resolveRepoForWorkspacePath,
  resolveScopedWindowRepoPath,
} from "@/lib/workspace-git-repos"
import type { WorkspaceGitEntry, WorkspaceNestedRepo } from "@/lib/types"

const REPOS: WorkspaceNestedRepo[] = [
  {
    rel_path: "codeg",
    abs_path: "/Users/violet/projects/coder/codeg",
    name: "codeg",
    branch: "private",
    detached: false,
    short_sha: null,
    is_worktree: false,
  },
  {
    rel_path: "pi-oneapi",
    abs_path: "/Users/violet/projects/coder/pi-oneapi",
    name: "pi-oneapi",
    branch: "main",
    detached: false,
    short_sha: null,
    is_worktree: false,
  },
]

describe("workspace-git-repos", () => {
  it("resolves workspace-relative and absolute paths to the owning direct child repo", () => {
    const root = "/Users/violet/projects/coder"

    expect(
      resolveRepoForWorkspacePath(root, REPOS, "codeg/src/app.tsx")
    ).toEqual({
      repo: REPOS[0],
      repoPath: "/Users/violet/projects/coder/codeg",
      relPathInRepo: "src/app.tsx",
    })

    expect(resolveRepoForWorkspacePath(root, REPOS, "codeg")).toEqual({
      repo: REPOS[0],
      repoPath: "/Users/violet/projects/coder/codeg",
      relPathInRepo: "",
    })

    expect(
      resolveRepoForWorkspacePath(
        root,
        REPOS,
        "/Users/violet/projects/coder/pi-oneapi/README.md"
      )
    ).toEqual({
      repo: REPOS[1],
      repoPath: "/Users/violet/projects/coder/pi-oneapi",
      relPathInRepo: "README.md",
    })

    expect(resolveRepoForWorkspacePath(root, REPOS, "README.md")).toBeNull()
    expect(
      resolveRepoForWorkspacePath(root, REPOS, "other-dir/foo.ts")
    ).toBeNull()
  })

  it("groups workspace-prefixed git entries by repo and strips repo prefix", () => {
    const entries: WorkspaceGitEntry[] = [
      { path: "codeg/src/a.ts", status: "M", additions: 5, deletions: 2 },
      { path: "codeg/new.ts", status: "??", additions: 0, deletions: 0 },
      { path: "other/ignored.ts", status: "M", additions: 1, deletions: 0 },
    ]

    const groups = groupGitEntriesByRepo(REPOS, entries)
    expect(groups).toHaveLength(2)
    expect(groups[0].repo.rel_path).toBe("codeg")
    expect(groups[0].trackedCount).toBe(1)
    expect(groups[0].untrackedCount).toBe(1)
    expect(groups[0].entries).toEqual([
      {
        workspacePath: "codeg/src/a.ts",
        repoPath: "src/a.ts",
        status: "M",
        additions: 5,
        deletions: 2,
      },
      {
        workspacePath: "codeg/new.ts",
        repoPath: "new.ts",
        status: "??",
        additions: 0,
        deletions: 0,
      },
    ])
    expect(groups[1].repo.rel_path).toBe("pi-oneapi")
    expect(groups[1].entries).toEqual([])
  })

  it("extracts basenames and stable window suffixes", () => {
    expect(getPathBasename("/Users/violet/projects/coder/codeg/")).toBe("codeg")
    expect(getPathBasename("C:\\work\\coder\\codeg")).toBe("codeg")
    expect(repoPathWindowKeySuffix(null)).toBe("")
    expect(repoPathWindowKeySuffix("/a/b")).toMatch(/^-[0-9a-f]{8}$/)
    expect(repoPathWindowKeySuffix("/a/b")).not.toBe(
      repoPathWindowKeySuffix("/a/c")
    )
  })

  it("round-trips diff file tab ids with and without repoPath", () => {
    const plain = buildFileTabId({
      kind: "diff-working",
      folderId: 7,
      path: "package.json",
    })
    expect(plain).toBe("diff:working:7:package.json")
    expect(parseFileTabId(plain)).toEqual({
      kind: "diff-working",
      folderId: 7,
      path: "package.json",
    })

    const scopedA = buildFileTabId({
      kind: "diff-working",
      folderId: 7,
      path: "package.json",
      repoPath: "/Users/violet/projects/coder/codeg",
    })
    const scopedB = buildFileTabId({
      kind: "diff-working",
      folderId: 7,
      path: "package.json",
      repoPath: "/Users/violet/projects/coder/pi-oneapi",
    })
    expect(scopedA).not.toBe(scopedB)
    expect(parseFileTabId(scopedA)).toEqual({
      kind: "diff-working",
      folderId: 7,
      path: "package.json",
      repoPath: "/Users/violet/projects/coder/codeg",
    })

    const commitScoped = buildFileTabId({
      kind: "diff-commit",
      folderId: 7,
      commit: "abc1234",
      path: null,
      repoPath: "/Users/violet/projects/coder/codeg",
    })
    expect(parseFileTabId(commitScoped)).toEqual({
      kind: "diff-commit",
      folderId: 7,
      commit: "abc1234",
      path: null,
      repoPath: "/Users/violet/projects/coder/codeg",
    })

    // Single-repo branch or session group literally named "repo" must not be
    // misparsed as a nested repoPath suffix.
    const branchNamedRepo = buildFileTabId({
      kind: "diff-branch",
      folderId: 7,
      branch: "repo",
      path: "README.md",
    })
    expect(parseFileTabId(branchNamedRepo)).toEqual({
      kind: "diff-branch",
      folderId: 7,
      branch: "repo",
      path: "README.md",
    })

    const sessionNamedRepo = buildFileTabId({
      kind: "diff-session",
      folderId: 7,
      groupLabel: "repo",
      path: "src/app.tsx",
    })
    expect(parseFileTabId(sessionNamedRepo)).toEqual({
      kind: "diff-session",
      folderId: 7,
      groupLabel: "repo",
      path: "src/app.tsx",
    })
  })

  it("enforces direct-child workspace boundary for window repoPath", () => {
    const root = "/Users/violet/projects/coder"
    expect(resolveScopedWindowRepoPath(root, null)).toBe(root)
    expect(resolveScopedWindowRepoPath(root, root)).toBe(root)
    expect(resolveScopedWindowRepoPath(root, `${root}/codeg`)).toBe(
      `${root}/codeg`
    )
    // Reject traversal, outside paths, nested depth >= 2, and hidden dirs
    expect(resolveScopedWindowRepoPath(root, `${root}/../etc`)).toBe(root)
    expect(resolveScopedWindowRepoPath(root, "/etc/passwd")).toBe(root)
    expect(resolveScopedWindowRepoPath(root, `${root}/codeg/sub`)).toBe(root)
    expect(resolveScopedWindowRepoPath(root, `${root}/.git-backup`)).toBe(root)
  })
})
