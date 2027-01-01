"use client"

import { useMemo, useState } from "react"
import {
  Check,
  ChevronDown,
  FolderGit2,
  GitBranch,
  GitCommitHorizontal,
} from "lucide-react"
import { useTranslations } from "next-intl"
import { Button } from "@/components/ui/button"
import {
  Command,
  CommandEmpty,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
} from "@/components/ui/command"
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover"
import { PhoneSheet } from "@/components/shared/phone-sheet"
import { useMobileUi } from "@/contexts/mobile-ui-context"
import { useScrollbarSafeDismiss } from "@/hooks/use-scrollbar-safe-dismiss"
import { cn } from "@/lib/utils"
import type { WorkspaceNestedRepo } from "@/lib/types"

export const ALL_REPOS_VALUE = "__all__"

interface NestedRepoPickerProps {
  repos: readonly WorkspaceNestedRepo[]
  /** Selected repo `rel_path`, or `ALL_REPOS_VALUE` when `includeAllOption` is enabled. */
  value: string | null
  onChange: (relPath: string) => void
  /** Include an "All repositories" aggregate option (used by Changes tab). */
  includeAllOption?: boolean
  /** Optional map of `rel_path -> changed file count` for badges. */
  changeCountByRepo?: ReadonlyMap<string, number>
  disabled?: boolean
  className?: string
  side?: "top" | "bottom"
  /** Force inline Popover even on mobile (avoids nested PhoneSheet overlays). */
  preferPopover?: boolean
}

function repoHeadLabel(repo: WorkspaceNestedRepo): string | null {
  if (repo.branch) return repo.branch
  if (repo.detached && repo.short_sha) return repo.short_sha
  return null
}

export function NestedRepoPicker({
  repos,
  value,
  onChange,
  includeAllOption = false,
  changeCountByRepo,
  disabled = false,
  className,
  side = "bottom",
  preferPopover = false,
}: NestedRepoPickerProps) {
  const t = useTranslations("Folder.multiRepo")
  const phone = useMobileUi()
  const [open, setOpen] = useState(false)
  const { contentRef, onPointerDownOutside, onFocusOutside } =
    useScrollbarSafeDismiss()

  const totalDirtyRepos = useMemo(() => {
    if (!changeCountByRepo) return 0
    let count = 0
    for (const repo of repos) {
      if ((changeCountByRepo.get(repo.rel_path) ?? 0) > 0) {
        count += 1
      }
    }
    return count
  }, [changeCountByRepo, repos])

  const totalChanges = useMemo(() => {
    if (!changeCountByRepo) return 0
    let count = 0
    for (const repo of repos) {
      count += changeCountByRepo.get(repo.rel_path) ?? 0
    }
    return count
  }, [changeCountByRepo, repos])

  const selectedRepo = useMemo(
    () =>
      value && value !== ALL_REPOS_VALUE
        ? (repos.find((r) => r.rel_path === value) ?? null)
        : null,
    [repos, value]
  )

  const triggerLabel =
    includeAllOption && (!value || value === ALL_REPOS_VALUE)
      ? t("allReposCount", { count: repos.length })
      : (selectedRepo?.name ?? repos[0]?.name ?? t("selectRepo"))

  const triggerTitle = selectedRepo
    ? `${selectedRepo.name}${repoHeadLabel(selectedRepo) ? ` (${repoHeadLabel(selectedRepo)})` : ""}`
    : triggerLabel

  const handleSelect = (nextValue: string) => {
    onChange(nextValue)
    setOpen(false)
  }

  const trigger = (
    <Button
      type="button"
      variant="ghost"
      size="xs"
      disabled={disabled || repos.length === 0}
      title={triggerTitle}
      className={cn(
        "h-7 max-w-[11rem] min-w-0 shrink gap-1 rounded-4xl px-2 text-xs font-medium text-foreground/90 hover:bg-muted/70",
        className
      )}
    >
      <FolderGit2 className="size-3.5 shrink-0 text-muted-foreground" />
      <span className="min-w-0 truncate">{triggerLabel}</span>
      {includeAllOption &&
      (!value || value === ALL_REPOS_VALUE) &&
      totalDirtyRepos > 0 ? (
        <span className="shrink-0 rounded-full bg-primary/15 px-1.5 py-0.25 text-3xs font-semibold text-primary tabular-nums">
          {totalChanges}
        </span>
      ) : null}
      <ChevronDown className="size-3 shrink-0 text-muted-foreground/70" />
    </Button>
  )

  const list = (
    <Command className="bg-transparent">
      {repos.length > 5 && (
        <CommandInput
          placeholder={t("searchReposPlaceholder")}
          className="h-8 text-xs"
        />
      )}
      <CommandList className="max-h-72">
        <CommandEmpty className="py-4 text-center text-xs text-muted-foreground">
          {t("noMatchingRepos")}
        </CommandEmpty>
        <CommandGroup>
          {includeAllOption && (
            <CommandItem
              value="__all__ all repositories"
              onSelect={() => handleSelect(ALL_REPOS_VALUE)}
              className="flex items-center gap-2 text-xs"
            >
              <Check
                className={cn(
                  "size-3.5 shrink-0",
                  !value || value === ALL_REPOS_VALUE
                    ? "opacity-100"
                    : "opacity-0"
                )}
              />
              <FolderGit2 className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="min-w-0 flex-1 truncate font-medium">
                {t("allReposCount", { count: repos.length })}
              </span>
              {totalChanges > 0 && (
                <span className="shrink-0 rounded-full bg-primary/15 px-1.5 py-0.5 text-3xs font-medium text-primary tabular-nums">
                  {totalChanges}
                </span>
              )}
            </CommandItem>
          )}
          {repos.map((repo) => {
            const head = repoHeadLabel(repo)
            const count = changeCountByRepo?.get(repo.rel_path) ?? 0
            const isSelected = value === repo.rel_path
            return (
              <CommandItem
                key={repo.rel_path}
                value={`${repo.name} ${repo.rel_path} ${head ?? ""}`}
                onSelect={() => handleSelect(repo.rel_path)}
                className="flex items-center gap-2 text-xs"
              >
                <Check
                  className={cn(
                    "size-3.5 shrink-0",
                    isSelected ? "opacity-100" : "opacity-0"
                  )}
                />
                <div className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate font-medium">{repo.name}</span>
                  {head && (
                    <span className="inline-flex items-center gap-1 truncate text-3xs text-muted-foreground">
                      {repo.detached ? (
                        <GitCommitHorizontal className="size-2.5 shrink-0" />
                      ) : (
                        <GitBranch className="size-2.5 shrink-0" />
                      )}
                      <span className="truncate">{head}</span>
                    </span>
                  )}
                </div>
                {count > 0 && (
                  <span className="shrink-0 rounded-full bg-muted px-1.5 py-0.5 text-3xs font-medium text-foreground/80 tabular-nums">
                    {count}
                  </span>
                )}
              </CommandItem>
            )
          })}
        </CommandGroup>
      </CommandList>
    </Command>
  )

  if (phone && !preferPopover) {
    return (
      <PhoneSheet
        open={open}
        onOpenChange={setOpen}
        title={t("selectRepo")}
        trigger={trigger}
      >
        {list}
      </PhoneSheet>
    )
  }

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>{trigger}</PopoverTrigger>
      <PopoverContent
        ref={contentRef}
        side={side}
        align="start"
        onPointerDownOutside={onPointerDownOutside}
        onFocusOutside={onFocusOutside}
        className="w-64 p-1"
      >
        {list}
      </PopoverContent>
    </Popover>
  )
}
