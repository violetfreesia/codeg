"use client"

import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react"
import {
  ChevronDown,
  ChevronRight,
  CloudDownload,
  CloudUpload,
  Download,
  ExternalLink,
  FolderGit2,
  GitBranch,
  GitCommitHorizontal,
  GitCompare,
  MoreHorizontal,
  Plus,
  RefreshCw,
  Send,
  Sparkles,
  Square,
  Trash2,
  Undo2,
  Archive,
  ArchiveRestore,
  X,
} from "lucide-react"
import { useTranslations } from "next-intl"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { ScrollArea } from "@/components/ui/scroll-area"
import { Textarea } from "@/components/ui/textarea"
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog"
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import {
  ALL_REPOS_VALUE,
  NestedRepoPicker,
} from "@/components/layout/nested-repo-picker"
import { WorkspaceDegradedBanner } from "@/components/layout/workspace-degraded-banner"
import { useWorkspaceActions } from "@/contexts/workspace-context"
import { useCommitMessageGeneration } from "@/hooks/use-commit-message-generation"
import { useGitQuickActions } from "@/hooks/use-git-quick-actions"
import { useImeGuard } from "@/hooks/use-ime-guard"
import {
  deleteFileTreeEntry,
  gitAddFiles,
  gitCommit,
  gitRollbackFile,
} from "@/lib/api"
import { toErrorMessage } from "@/lib/app-error"
import { cn } from "@/lib/utils"
import {
  getPathBasename,
  groupGitEntriesByRepo,
  type NestedRepoChangeGroup,
  type NestedRepoGitEntry,
} from "@/lib/workspace-git-repos"
import type {
  FolderDetail,
  WorkspaceGitEntry,
  WorkspaceNestedRepo,
} from "@/lib/types"

interface MultiRepoChangesViewProps {
  folder: FolderDetail
  nestedRepos: readonly WorkspaceNestedRepo[]
  gitEntries: readonly WorkspaceGitEntry[]
  degraded: boolean
  onRetry: () => Promise<void>
  onRequestResync: (reason?: string) => Promise<void>
}

interface FileConfirmTarget {
  repo: WorkspaceNestedRepo
  entry: NestedRepoGitEntry
  name: string
}

function statusBadgeMeta(status: string): {
  label: string
  className: string
} {
  const code = status.trim()
  if (code === "??") {
    return { label: "U", className: "text-emerald-500" }
  }
  if (code.includes("A")) {
    return { label: "A", className: "text-emerald-500" }
  }
  if (code.includes("D")) {
    return { label: "D", className: "text-destructive" }
  }
  if (code.includes("R")) {
    return { label: "R", className: "text-sky-500" }
  }
  if (code.includes("U")) {
    return { label: "!", className: "text-destructive" }
  }
  return { label: "M", className: "text-amber-500" }
}

function parentDirOf(relPath: string): string {
  const normalized = relPath.replace(/\\/g, "/")
  const idx = normalized.lastIndexOf("/")
  return idx > 0 ? normalized.slice(0, idx) : ""
}

function RepoQuickActionsMenu({
  folderId,
  folderPath,
  repo,
  hasChanges,
  onCompleted,
  onOpenQuickCommit,
  onOpenAllDiff,
}: {
  folderId: number
  folderPath: string
  repo: WorkspaceNestedRepo
  hasChanges: boolean
  onCompleted: () => void
  onOpenQuickCommit: () => void
  onOpenAllDiff: () => void
}) {
  const tBranch = useTranslations("Folder.branchDropdown")
  const tCommon = useTranslations("Folder.common")
  const tMulti = useTranslations("Folder.multiRepo")
  const gitActions = useGitQuickActions({
    folderId,
    folderPath,
    repoPath: repo.abs_path,
    onCompleted,
  })

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            className="size-6 shrink-0 rounded-full text-muted-foreground hover:text-foreground"
            title={tMulti("repoActions", { name: repo.name })}
            onClick={(event) => event.stopPropagation()}
          >
            <MoreHorizontal className="size-3.5" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="w-48">
          {hasChanges && (
            <>
              <DropdownMenuItem onSelect={onOpenQuickCommit}>
                <Send className="size-3.5" />
                {tMulti("quickCommitHere")}
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={onOpenAllDiff}>
                <GitCompare className="size-3.5" />
                {tCommon("viewDiff")}
              </DropdownMenuItem>
              <DropdownMenuSeparator />
            </>
          )}
          <DropdownMenuItem
            disabled={gitActions.running}
            onSelect={gitActions.pull}
          >
            <Download className="size-3.5" />
            {tBranch("pullCode")}
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={gitActions.running}
            onSelect={gitActions.fetchAll}
          >
            <CloudDownload className="size-3.5" />
            {tBranch("fetchRemoteBranches")}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem onSelect={gitActions.openCommitWindow}>
            <GitCommitHorizontal className="size-3.5" />
            {tBranch("openCommitWindow")}
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => gitActions.openPushWindow()}>
            <CloudUpload className="size-3.5" />
            {tBranch("pushCode")}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem onSelect={gitActions.openStashDialog}>
            <Archive className="size-3.5" />
            {tBranch("stashChanges")}
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={gitActions.openUnstashWindow}>
            <ArchiveRestore className="size-3.5" />
            {tBranch("stashPop")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      {gitActions.dialogs}
    </>
  )
}

export function MultiRepoChangesView({
  folder,
  nestedRepos,
  gitEntries,
  degraded,
  onRetry,
  onRequestResync,
}: MultiRepoChangesViewProps) {
  const t = useTranslations("Folder.gitChangesTab")
  const tBranch = useTranslations("Folder.branchDropdown")
  const tMulti = useTranslations("Folder.multiRepo")
  const tCommon = useTranslations("Folder.common")
  const tGenerate = useTranslations("CommitMessageGeneration")
  const ime = useImeGuard()
  const { openFilePreview, openWorkingTreeDiff } = useWorkspaceActions()

  const [selectedFilter, setSelectedFilter] = useState<string>(ALL_REPOS_VALUE)
  // Track explicit user expand/collapse overrides per repo `rel_path`.
  // Default (absent from map): expanded iff the repo has changes.
  const [expandedOverrides, setExpandedOverrides] = useState<
    Record<string, boolean>
  >({})
  const [cleanSectionExpanded, setCleanSectionExpanded] = useState(false)
  const [quickCommitRepoRel, setQuickCommitRepoRel] = useState<string | null>(
    null
  )
  const [commitMessage, setCommitMessage] = useState("")
  const [committing, setCommitting] = useState(false)
  const [refreshing, setRefreshing] = useState(false)
  const [rollbackTarget, setRollbackTarget] =
    useState<FileConfirmTarget | null>(null)
  const [rollingBack, setRollingBack] = useState(false)
  const [deleteTarget, setDeleteTarget] = useState<FileConfirmTarget | null>(
    null
  )
  const [deleting, setDeleting] = useState(false)
  const commitInputRef = useRef<HTMLTextAreaElement>(null)
  const quickCommitRepoRelRef = useRef<string | null>(null)

  const groups = useMemo<NestedRepoChangeGroup[]>(
    () => groupGitEntriesByRepo(nestedRepos, gitEntries),
    [nestedRepos, gitEntries]
  )

  const changeCountByRepo = useMemo(() => {
    const map = new Map<string, number>()
    for (const group of groups) {
      map.set(group.repo.rel_path, group.entries.length)
    }
    return map
  }, [groups])

  // If the previously filtered repo vanished from disk, fall back to "All".
  const effectiveFilter =
    selectedFilter !== ALL_REPOS_VALUE &&
    !nestedRepos.some((repo) => repo.rel_path === selectedFilter)
      ? ALL_REPOS_VALUE
      : selectedFilter

  const visibleGroups = useMemo(() => {
    if (effectiveFilter === ALL_REPOS_VALUE) return groups
    return groups.filter((group) => group.repo.rel_path === effectiveFilter)
  }, [effectiveFilter, groups])

  const dirtyGroups = useMemo(
    () => visibleGroups.filter((group) => group.entries.length > 0),
    [visibleGroups]
  )
  const cleanGroups = useMemo(
    () => visibleGroups.filter((group) => group.entries.length === 0),
    [visibleGroups]
  )

  // Quick-commit target repo: either explicitly anchored via a repo row or the
  // single filtered repo when it has changes.
  const quickCommitGroup = useMemo(() => {
    if (quickCommitRepoRel) {
      const found = groups.find(
        (g) => g.repo.rel_path === quickCommitRepoRel && g.entries.length > 0
      )
      if (found) return found
    }
    if (effectiveFilter !== ALL_REPOS_VALUE) {
      const found = groups.find(
        (g) => g.repo.rel_path === effectiveFilter && g.entries.length > 0
      )
      if (found) return found
    }
    return null
  }, [effectiveFilter, groups, quickCommitRepoRel])

  const quickCommitFiles = useMemo(
    () => quickCommitGroup?.entries.map((e) => e.repoPath) ?? [],
    [quickCommitGroup]
  )
  useLayoutEffect(() => {
    quickCommitRepoRelRef.current = quickCommitGroup?.repo.rel_path ?? null
  }, [quickCommitGroup?.repo.rel_path])

  const generation = useCommitMessageGeneration({
    path: quickCommitGroup?.repo.abs_path ?? null,
    folderId: folder.id,
  })

  const canQuickCommit =
    Boolean(quickCommitGroup) &&
    commitMessage.trim().length > 0 &&
    quickCommitFiles.length > 0 &&
    !committing &&
    !generation.generating

  const handleManualRefresh = useCallback(async () => {
    setRefreshing(true)
    try {
      await onRequestResync("git_action:manual_refresh")
    } finally {
      setRefreshing(false)
    }
  }, [onRequestResync])

  const handleOpenQuickCommit = useCallback((relPath: string) => {
    setQuickCommitRepoRel(relPath)
    setExpandedOverrides((prev) => ({ ...prev, [relPath]: true }))
    requestAnimationFrame(() => {
      commitInputRef.current?.focus()
    })
  }, [])

  const handleQuickCommit = useCallback(async () => {
    const target = quickCommitGroup
    const message = commitMessage.trim()
    if (!target || !message || quickCommitFiles.length === 0 || committing) {
      return
    }
    setCommitting(true)
    try {
      const result = await gitCommit(
        target.repo.abs_path,
        message,
        quickCommitFiles,
        folder.id
      )
      setCommitMessage("")
      toast.success(tBranch("toasts.commitCodeCompleted"), {
        id: `git-commit-succeeded:${folder.id}`,
        description: `${target.repo.name} · ${tBranch("toasts.committedFiles", {
          count: result.committed_files,
        })}`,
      })
      await onRequestResync("git_action:commit")
    } catch (error) {
      toast.error(t("toasts.commitFailed"), {
        description: toErrorMessage(error),
      })
    } finally {
      setCommitting(false)
    }
  }, [
    commitMessage,
    committing,
    folder.id,
    onRequestResync,
    quickCommitFiles,
    quickCommitGroup,
    t,
    tBranch,
  ])

  const handleGenerateCommitMessage = useCallback(async () => {
    if (!quickCommitGroup || quickCommitFiles.length === 0) return
    const targetRelPath = quickCommitGroup.repo.rel_path
    const result = await generation.generate({
      files: quickCommitFiles,
      draft: commitMessage,
      fallbackAgent: null,
    })
    if (result?.message && quickCommitRepoRelRef.current === targetRelPath) {
      setCommitMessage(result.message)
    }
  }, [commitMessage, generation, quickCommitFiles, quickCommitGroup])

  const handleAddFile = useCallback(
    async (repo: WorkspaceNestedRepo, entry: NestedRepoGitEntry) => {
      try {
        await gitAddFiles(repo.abs_path, [entry.repoPath])
        toast.success(
          t("toasts.addedToVcs", { name: getPathBasename(entry.repoPath) })
        )
        await onRequestResync("git_action:add")
      } catch (error) {
        toast.error(t("toasts.addToVcsFailed"), {
          description: toErrorMessage(error),
        })
      }
    },
    [onRequestResync, t]
  )

  const handleConfirmRollback = useCallback(async () => {
    if (!rollbackTarget || rollingBack) return
    setRollingBack(true)
    try {
      await gitRollbackFile(
        rollbackTarget.repo.abs_path,
        rollbackTarget.entry.repoPath
      )
      toast.success(t("toasts.rolledBack", { name: rollbackTarget.name }))
      setRollbackTarget(null)
      await onRequestResync("git_action:rollback")
    } catch (error) {
      toast.error(t("toasts.rollbackFailed"), {
        description: toErrorMessage(error),
      })
    } finally {
      setRollingBack(false)
    }
  }, [onRequestResync, rollbackTarget, rollingBack, t])

  const handleConfirmDelete = useCallback(async () => {
    if (!deleteTarget || deleting) return
    setDeleting(true)
    try {
      await deleteFileTreeEntry(
        deleteTarget.repo.abs_path,
        deleteTarget.entry.repoPath
      )
      toast.success(t("toasts.deleted", { name: deleteTarget.name }))
      setDeleteTarget(null)
      await onRequestResync("git_action:delete")
    } catch (error) {
      toast.error(t("toasts.deleteFailed"), {
        description: toErrorMessage(error),
      })
    } finally {
      setDeleting(false)
    }
  }, [deleteTarget, deleting, onRequestResync, t])

  const toggleRepoExpanded = useCallback(
    (relPath: string, defaultExpanded: boolean) => {
      setExpandedOverrides((prev) => {
        const current = prev[relPath] ?? defaultExpanded
        return { ...prev, [relPath]: !current }
      })
    },
    []
  )

  const renderRepoGroup = (
    group: NestedRepoChangeGroup,
    defaultExpanded: boolean
  ) => {
    const { repo, entries } = group
    const expanded = expandedOverrides[repo.rel_path] ?? defaultExpanded
    const hasChanges = entries.length > 0
    const branchLabel =
      repo.branch ?? (repo.detached && repo.short_sha ? repo.short_sha : null)
    const isQuickCommitActive =
      quickCommitGroup?.repo.rel_path === repo.rel_path

    return (
      <section
        key={repo.rel_path}
        className="border-b border-border/40 last:border-b-0"
      >
        <div
          role="button"
          tabIndex={0}
          onClick={() => toggleRepoExpanded(repo.rel_path, defaultExpanded)}
          onKeyDown={(event) => {
            if (event.key === "Enter" || event.key === " ") {
              event.preventDefault()
              toggleRepoExpanded(repo.rel_path, defaultExpanded)
            }
          }}
          className={cn(
            "group flex h-8 cursor-pointer select-none items-center gap-1.5 px-2 text-xs transition-colors hover:bg-muted/50",
            isQuickCommitActive && "bg-muted/40"
          )}
        >
          {expanded ? (
            <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
          ) : (
            <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" />
          )}
          <FolderGit2 className="size-3.5 shrink-0 text-muted-foreground" />
          <span className="min-w-0 truncate font-medium text-foreground">
            {repo.name}
          </span>
          {branchLabel && (
            <span
              className="inline-flex max-w-[7rem] shrink-0 items-center gap-0.5 rounded bg-muted/80 px-1.5 py-0.5 text-3xs text-muted-foreground"
              title={branchLabel}
            >
              {repo.detached ? (
                <GitCommitHorizontal className="size-2.5 shrink-0" />
              ) : (
                <GitBranch className="size-2.5 shrink-0" />
              )}
              <span className="truncate">{branchLabel}</span>
            </span>
          )}
          <div className="ml-auto flex shrink-0 items-center gap-1">
            {hasChanges && (
              <>
                <span className="rounded-full bg-primary/15 px-1.5 py-0.25 text-3xs font-medium text-primary tabular-nums">
                  {entries.length}
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  className="size-6 rounded-full text-muted-foreground opacity-0 transition-opacity hover:text-foreground group-hover:opacity-100 focus-visible:opacity-100"
                  title={tMulti("quickCommitHere")}
                  onClick={(event) => {
                    event.stopPropagation()
                    handleOpenQuickCommit(repo.rel_path)
                  }}
                >
                  <Send className="size-3" />
                </Button>
              </>
            )}
            <RepoQuickActionsMenu
              folderId={folder.id}
              folderPath={folder.path}
              repo={repo}
              hasChanges={hasChanges}
              onCompleted={() => {
                void onRequestResync("git_action:repo_quick_action")
              }}
              onOpenQuickCommit={() => handleOpenQuickCommit(repo.rel_path)}
              onOpenAllDiff={() => {
                void openWorkingTreeDiff(undefined, {
                  folderId: folder.id,
                  repoPath: repo.abs_path,
                })
              }}
            />
          </div>
        </div>

        {expanded && (
          <div className="pb-1">
            {entries.length === 0 ? (
              <div className="px-7 py-1.5 text-2xs text-muted-foreground">
                {t("noChanges")}
              </div>
            ) : (
              entries.map((entry) => {
                const name = getPathBasename(entry.repoPath)
                const dir = parentDirOf(entry.repoPath)
                const badge = statusBadgeMeta(entry.status)
                const isUntracked = entry.status === "??"
                return (
                  <ContextMenu key={entry.workspacePath}>
                    <ContextMenuTrigger asChild>
                      <button
                        type="button"
                        onClick={() => {
                          void openWorkingTreeDiff(entry.repoPath, {
                            folderId: folder.id,
                            repoPath: repo.abs_path,
                          })
                        }}
                        title={entry.repoPath}
                        className="flex w-full items-center gap-1.5 py-1 pl-6 pr-2.5 text-left text-xs transition-colors hover:bg-muted/60"
                      >
                        <span
                          className={cn(
                            "w-3 shrink-0 text-center font-mono text-2xs font-semibold",
                            badge.className
                          )}
                        >
                          {badge.label}
                        </span>
                        <span className="min-w-0 truncate text-foreground/95">
                          {name}
                        </span>
                        {dir && (
                          <span className="min-w-0 flex-1 truncate text-2xs text-muted-foreground/70">
                            {dir}
                          </span>
                        )}
                        {(entry.additions > 0 || entry.deletions > 0) && (
                          <span className="ml-auto shrink-0 font-mono text-3xs tabular-nums">
                            {entry.additions > 0 && (
                              <span className="text-emerald-500">
                                +{entry.additions}
                              </span>
                            )}
                            {entry.additions > 0 && entry.deletions > 0 && " "}
                            {entry.deletions > 0 && (
                              <span className="text-destructive">
                                -{entry.deletions}
                              </span>
                            )}
                          </span>
                        )}
                      </button>
                    </ContextMenuTrigger>
                    <ContextMenuContent>
                      <ContextMenuItem
                        onSelect={() => {
                          void openWorkingTreeDiff(entry.repoPath, {
                            folderId: folder.id,
                            repoPath: repo.abs_path,
                          })
                        }}
                      >
                        <GitCompare className="size-3.5" />
                        {tCommon("viewDiff")}
                      </ContextMenuItem>
                      <ContextMenuItem
                        onSelect={() => {
                          void openFilePreview(entry.workspacePath, {
                            folderId: folder.id,
                          })
                        }}
                      >
                        <ExternalLink className="size-3.5" />
                        {tCommon("openFile")}
                      </ContextMenuItem>
                      <ContextMenuSeparator />
                      <ContextMenuItem
                        onSelect={() => void handleAddFile(repo, entry)}
                      >
                        <Plus className="size-3.5" />
                        {t("actions.addToVcs")}
                      </ContextMenuItem>
                      {!isUntracked ? (
                        <ContextMenuItem
                          variant="destructive"
                          onSelect={() =>
                            setRollbackTarget({ repo, entry, name })
                          }
                        >
                          <Undo2 className="size-3.5" />
                          {t("actions.rollback")}
                        </ContextMenuItem>
                      ) : (
                        <ContextMenuItem
                          variant="destructive"
                          onSelect={() =>
                            setDeleteTarget({ repo, entry, name })
                          }
                        >
                          <Trash2 className="size-3.5" />
                          {t("actions.delete")}
                        </ContextMenuItem>
                      )}
                    </ContextMenuContent>
                  </ContextMenu>
                )
              })
            )}
          </div>
        )}
      </section>
    )
  }

  return (
    <div className="flex h-full min-h-0 flex-col">
      {/* Top filter bar */}
      <div className="flex h-10 shrink-0 items-center gap-1 border-b border-border/50 px-2">
        <NestedRepoPicker
          repos={nestedRepos}
          value={effectiveFilter}
          onChange={(next) => {
            setSelectedFilter(next)
            if (next === ALL_REPOS_VALUE) {
              setQuickCommitRepoRel(null)
            }
          }}
          includeAllOption
          changeCountByRepo={changeCountByRepo}
        />
        <span className="ml-auto truncate text-2xs text-muted-foreground tabular-nums">
          {dirtyGroups.length > 0
            ? tMulti("dirtyReposSummary", {
                dirty: dirtyGroups.length,
                total: visibleGroups.length,
              })
            : tMulti("allCleanSummary", { total: visibleGroups.length })}
        </span>
        <Button
          type="button"
          variant="ghost"
          size="icon-xs"
          className="size-7 shrink-0 rounded-full text-muted-foreground hover:text-foreground"
          title={t("actions.refresh")}
          disabled={refreshing}
          onClick={() => void handleManualRefresh()}
        >
          <RefreshCw className={cn("size-3.5", refreshing && "animate-spin")} />
        </Button>
      </div>

      {/* Anchored single-repo quick commit box */}
      {quickCommitGroup && (
        <div className="shrink-0 space-y-1.5 border-b border-border/50 bg-muted/20 px-2 py-2">
          <div className="flex items-center justify-between gap-1 text-2xs text-muted-foreground">
            <span className="inline-flex min-w-0 items-center gap-1 font-medium text-foreground">
              <FolderGit2 className="size-3 shrink-0 text-primary" />
              <span className="truncate">
                {tMulti("committingTo", { name: quickCommitGroup.repo.name })}
              </span>
              <span className="shrink-0 text-muted-foreground tabular-nums">
                ({quickCommitGroup.entries.length})
              </span>
            </span>
            {effectiveFilter === ALL_REPOS_VALUE && (
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                className="size-5 rounded-full"
                onClick={() => setQuickCommitRepoRel(null)}
              >
                <X className="size-3" />
              </Button>
            )}
          </div>
          <div className="flex items-start gap-1">
            <Textarea
              ref={commitInputRef}
              rows={1}
              value={commitMessage}
              onChange={(event) => setCommitMessage(event.target.value)}
              {...ime.props}
              onKeyDown={(event) => {
                if (ime.isComposing(event)) return
                if (event.key === "Enter" && !event.shiftKey) {
                  event.preventDefault()
                  if (canQuickCommit) void handleQuickCommit()
                }
              }}
              placeholder={t("quickCommit.placeholder")}
              readOnly={generation.generating}
              disabled={committing}
              className="min-h-8 max-h-28 min-w-0 flex-1 resize-none px-2 py-1.5 text-xs"
            />
            {generation.generating ? (
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                className="mt-0.5 size-7 shrink-0 rounded-full"
                title={tGenerate("stop", {
                  seconds: generation.elapsedSeconds,
                })}
                onClick={generation.stop}
              >
                <Square className="size-3 fill-current" />
              </Button>
            ) : (
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                className="mt-0.5 size-7 shrink-0 rounded-full text-muted-foreground hover:text-foreground"
                title={tGenerate("generate")}
                disabled={committing}
                onClick={() => void handleGenerateCommitMessage()}
              >
                <Sparkles className="size-3.5" />
              </Button>
            )}
          </div>
        </div>
      )}

      {degraded && <WorkspaceDegradedBanner onRetry={onRetry} />}

      <ScrollArea className="min-h-0 flex-1">
        <div>
          {dirtyGroups.map((group) => renderRepoGroup(group, true))}

          {cleanGroups.length > 0 && effectiveFilter === ALL_REPOS_VALUE ? (
            <div className="border-t border-border/40">
              <button
                type="button"
                onClick={() => setCleanSectionExpanded((prev) => !prev)}
                className="flex h-8 w-full items-center gap-1.5 px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-muted/40 hover:text-foreground"
              >
                {cleanSectionExpanded ? (
                  <ChevronDown className="size-3.5 shrink-0" />
                ) : (
                  <ChevronRight className="size-3.5 shrink-0" />
                )}
                <span>
                  {tMulti("cleanReposSection", { count: cleanGroups.length })}
                </span>
              </button>
              {cleanSectionExpanded &&
                cleanGroups.map((group) => renderRepoGroup(group, false))}
            </div>
          ) : (
            cleanGroups.map((group) => renderRepoGroup(group, true))
          )}
        </div>
      </ScrollArea>

      <AlertDialog
        open={rollbackTarget !== null}
        onOpenChange={(open) => {
          if (!open && !rollingBack) setRollbackTarget(null)
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("rollbackConfirm.title")}</AlertDialogTitle>
            <AlertDialogDescription>
              {rollbackTarget
                ? t("rollbackConfirm.descriptionWithTarget", {
                    kind: t("rollbackConfirm.kindFile"),
                    name: `${rollbackTarget.repo.name}/${rollbackTarget.entry.repoPath}`,
                  })
                : t("rollbackConfirm.descriptionFallback")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={rollingBack}>
              {tCommon("cancel")}
            </AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={rollingBack}
              onClick={(event) => {
                event.preventDefault()
                void handleConfirmRollback()
              }}
            >
              {tCommon("confirm")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <AlertDialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open && !deleting) setDeleteTarget(null)
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("deleteConfirm.title")}</AlertDialogTitle>
            <AlertDialogDescription>
              {deleteTarget
                ? t("deleteConfirm.descriptionWithTarget", {
                    kind: t("deleteConfirm.kindFile"),
                    name: `${deleteTarget.repo.name}/${deleteTarget.entry.repoPath}`,
                  })
                : t("deleteConfirm.descriptionFallback")}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deleting}>
              {tCommon("cancel")}
            </AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              disabled={deleting}
              onClick={(event) => {
                event.preventDefault()
                void handleConfirmDelete()
              }}
            >
              {tCommon("delete")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  )
}
