"use client"

import { useCallback, useState } from "react"
import {
  ChevronDown,
  Copy,
  Layers,
  MoreHorizontal,
  Package,
  Play,
  Plus,
  RotateCw,
  Square,
  Terminal,
} from "lucide-react"
import { useActiveFolder } from "@/contexts/active-folder-context"
import { useOptionalWorkbenchRoute } from "@/contexts/workbench-route-context"
import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { cn } from "@/lib/utils"
import { RUN_CONFIGS_ENABLED } from "../config"
import { useRunConfigMessages } from "../lib/messages"
import {
  draftFromConfig,
  emptyRunConfigDraft,
  temporaryConfigName,
} from "../lib/run-configs"
import type {
  RunConfigDraft,
  RunConfigKind,
  RunConfigPackageScript,
} from "../types"
import { useRunConfigs } from "../hooks/use-run-configs"
import { useRunShortcuts } from "../hooks/use-run-shortcuts"
import { useRunSessions } from "../hooks/use-run-sessions"
import { kindIcon } from "./config-list"
import { PackageScriptsDialog } from "./package-scripts-menu"
import { QuickRunDialog } from "./quick-run-dialog"
import { RunConfigDialog } from "./run-config-dialog"

function KindGlyph({
  kind,
  className,
}: {
  kind: RunConfigKind
  className?: string
}) {
  if (kind === "npm") return <Package className={className} />
  if (kind === "compound") return <Layers className={className} />
  return <Terminal className={className} />
}

export function RunWidget({ compact = false }: { compact?: boolean }) {
  const { m } = useRunConfigMessages()
  const { activeFolder } = useActiveFolder()
  const route = useOptionalWorkbenchRoute()
  const isConversations = route?.isConversations === true
  const folderId = activeFolder?.id ?? 0
  const folderPath = activeFolder?.path ?? ""

  const {
    configs,
    activeConfig,
    loading,
    refresh,
    select,
    save,
    remove,
    reorder,
    packageScripts,
    loadPackageScripts,
  } = useRunConfigs(folderId, folderPath)

  const sessions = useRunSessions(configs, {
    detectedPackageManager: packageScripts?.packageManager ?? null,
  })

  const [dialogOpen, setDialogOpen] = useState(false)
  const [dialogDraft, setDialogDraft] = useState<RunConfigDraft | null>(null)
  const [dialogSelectedId, setDialogSelectedId] = useState<number | null>(null)
  const [quickRunOpen, setQuickRunOpen] = useState(false)
  const [scriptsOpen, setScriptsOpen] = useState(false)
  const [scriptsLoading, setScriptsLoading] = useState(false)

  const isRunning = activeConfig
    ? sessions.runningConfigIds.has(activeConfig.id)
    : false

  useRunShortcuts({
    activeConfig,
    isRunning,
    run: sessions.run,
    rerun: sessions.rerun,
    stop: sessions.stop,
  })

  const openDialog = useCallback(
    (draft: RunConfigDraft | null, selectedId: number | null) => {
      setDialogDraft(draft)
      setDialogSelectedId(selectedId)
      setDialogOpen(true)
    },
    []
  )

  const handleRunOrStop = useCallback(() => {
    if (!activeConfig) return
    if (isRunning) void sessions.stop(activeConfig.id)
    else void sessions.run(activeConfig)
  }, [activeConfig, isRunning, sessions])

  const handlePickScript = useCallback(
    async (script: RunConfigPackageScript) => {
      const draft: RunConfigDraft = {
        ...emptyRunConfigDraft(),
        name: script.name,
        kind: "npm",
        command: script.name,
        packageManager: packageScripts?.packageManager ?? null,
        temporary: true,
      }
      const saved = await save(draft)
      await sessions.run(saved)
    },
    [packageScripts?.packageManager, save, sessions]
  )

  const handleQuickRun = useCallback(
    async (command: string, workingDir: string) => {
      const draft: RunConfigDraft = {
        ...emptyRunConfigDraft(),
        name: temporaryConfigName(command),
        command,
        workingDir,
        temporary: true,
      }
      const saved = await save(draft)
      await sessions.run(saved)
    },
    [save, sessions]
  )

  const openScripts = useCallback(() => {
    setScriptsOpen(true)
    if (!packageScripts) {
      setScriptsLoading(true)
      void loadPackageScripts().finally(() => setScriptsLoading(false))
    }
  }, [loadPackageScripts, packageScripts])

  if (!RUN_CONFIGS_ENABLED || !activeFolder || !isConversations) return null

  if (configs.length === 0) {
    return (
      <>
        <Button
          variant="ghost"
          size="sm"
          className="h-6 shrink-0 gap-1 rounded-4xl px-2 text-xs hover:text-foreground/80"
          onClick={() => openDialog(emptyRunConfigDraft(), null)}
          disabled={loading}
          title={loading ? m("widget.loading") : m("widget.addConfig")}
        >
          <Plus className="h-3 w-3" />
          {compact ? null : (
            <span className="hidden sm:inline">{m("widget.addConfig")}</span>
          )}
        </Button>
        <RunConfigDialog
          open={dialogOpen}
          onOpenChange={(open) => {
            setDialogOpen(open)
            if (!open) {
              setDialogDraft(null)
              setDialogSelectedId(null)
              void refresh()
            }
          }}
          folderId={folderId}
          folderPath={folderPath}
          configs={configs}
          packageScripts={packageScripts}
          loadPackageScripts={loadPackageScripts}
          initialDraft={dialogDraft}
          initialSelectedId={dialogSelectedId}
          onSave={save}
          onDelete={remove}
          onReorder={reorder}
        />
      </>
    )
  }

  return (
    <>
      <div className="group/cmd flex shrink-0 items-center rounded-4xl text-xs transition-colors hover:bg-foreground/10">
        <DropdownMenu
          onOpenChange={(open) => {
            if (open) void refresh()
          }}
        >
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              title={activeConfig?.name ?? m("widget.selectConfig")}
              className="flex h-6 min-w-0 items-center gap-1 rounded-l-4xl pr-1 pl-2 text-muted-foreground outline-none transition-colors hover:text-foreground"
            >
              <KindGlyph
                kind={activeConfig?.kind ?? "shell"}
                className="h-3 w-3 shrink-0"
              />
              <span
                className={cn("truncate", compact ? "max-w-16" : "max-w-28")}
              >
                {activeConfig?.name ?? m("widget.selectConfig")}
              </span>
              <ChevronDown className="h-3 w-3 shrink-0" />
            </button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="min-w-64">
            {loading && configs.length === 0 ? (
              <DropdownMenuItem disabled>
                {m("widget.loading")}
              </DropdownMenuItem>
            ) : null}
            {configs.map((config) => {
              const Icon = kindIcon(config.kind)
              const running = sessions.runningConfigIds.has(config.id)
              return (
                <DropdownMenuItem
                  key={config.id}
                  onClick={() => select(config.id)}
                  className={cn(
                    "flex items-center justify-between gap-4",
                    config.id === activeConfig?.id ? "bg-accent/60" : ""
                  )}
                >
                  <span className="flex min-w-0 items-center gap-1.5">
                    <Icon className="h-3 w-3 shrink-0 text-muted-foreground" />
                    <span className="truncate">{config.name}</span>
                    {config.temporary ? (
                      <span className="shrink-0 rounded bg-muted px-1 text-2xs text-muted-foreground">
                        {m("widget.temporary")}
                      </span>
                    ) : null}
                    {running ? (
                      <span
                        className="h-1.5 w-1.5 shrink-0 rounded-full bg-tone-success"
                        title={m("widget.running")}
                      />
                    ) : null}
                  </span>
                  <span className="max-w-32 truncate font-mono text-2xs text-muted-foreground">
                    {config.kind === "compound"
                      ? `${config.compound.configs.length}`
                      : config.command}
                  </span>
                </DropdownMenuItem>
              )
            })}
            <DropdownMenuSeparator />
            <DropdownMenuItem
              onClick={() => openDialog(null, activeConfig?.id ?? null)}
            >
              {m("widget.editConfigurations")}
            </DropdownMenuItem>
            <DropdownMenuItem
              onClick={() => openDialog(emptyRunConfigDraft(), null)}
            >
              {m("widget.newConfiguration")}
            </DropdownMenuItem>
            <DropdownMenuItem onClick={openScripts}>
              {m("widget.runPackageScript")}
            </DropdownMenuItem>
            <DropdownMenuItem onClick={() => setQuickRunOpen(true)}>
              {m("widget.runArbitraryCommand")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>

        <span
          aria-hidden
          className="h-3 w-px shrink-0 bg-border/70 transition-colors group-hover/cmd:bg-foreground/20"
        />

        {isRunning ? (
          <>
            <button
              type="button"
              onClick={() => {
                if (activeConfig) void sessions.rerun(activeConfig)
              }}
              title={m("widget.rerun")}
              aria-label={m("widget.rerun")}
              className="flex h-6 items-center px-1 text-muted-foreground outline-none transition-colors hover:text-foreground"
            >
              <RotateCw className="h-3 w-3" />
            </button>
            <button
              type="button"
              onClick={handleRunOrStop}
              title={m("widget.stop")}
              aria-label={m("widget.stop")}
              className="flex h-6 items-center rounded-r-4xl pr-2 pl-1 text-destructive outline-none transition-colors hover:text-destructive/80"
            >
              <Square className="h-3 w-3" />
            </button>
          </>
        ) : (
          <button
            type="button"
            onClick={handleRunOrStop}
            title={m("widget.run")}
            aria-label={m("widget.run")}
            className="flex h-6 items-center rounded-r-4xl pr-2 pl-1 text-tone-success outline-none transition-colors hover:text-foreground"
          >
            <Play className="h-3 w-3" />
          </button>
        )}

        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              title={m("widget.more")}
              aria-label={m("widget.more")}
              className="flex h-6 items-center rounded-r-4xl px-1.5 text-muted-foreground outline-none transition-colors hover:text-foreground"
            >
              <MoreHorizontal className="h-3.5 w-3.5" />
            </button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="min-w-52">
            <DropdownMenuItem
              onClick={() => openDialog(null, activeConfig?.id ?? null)}
            >
              {m("widget.editConfigurations")}
            </DropdownMenuItem>
            <DropdownMenuItem
              onClick={() => openDialog(emptyRunConfigDraft(), null)}
            >
              {m("widget.newConfiguration")}
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={!activeConfig}
              onClick={() => {
                if (!activeConfig) return
                openDialog(
                  {
                    ...draftFromConfig(activeConfig),
                    id: null,
                    name: `${activeConfig.name} copy`,
                    temporary: false,
                  },
                  null
                )
              }}
            >
              <Copy className="h-3.5 w-3.5" />
              {m("widget.duplicate")}
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>

      <RunConfigDialog
        open={dialogOpen}
        onOpenChange={(open) => {
          setDialogOpen(open)
          if (!open) {
            setDialogDraft(null)
            setDialogSelectedId(null)
            void refresh()
          }
        }}
        folderId={folderId}
        folderPath={folderPath}
        configs={configs}
        packageScripts={packageScripts}
        loadPackageScripts={loadPackageScripts}
        initialDraft={dialogDraft}
        initialSelectedId={dialogSelectedId}
        onSave={save}
        onDelete={remove}
        onReorder={reorder}
      />
      <QuickRunDialog
        open={quickRunOpen}
        onOpenChange={setQuickRunOpen}
        onRun={handleQuickRun}
      />
      <PackageScriptsDialog
        open={scriptsOpen}
        onOpenChange={setScriptsOpen}
        scripts={packageScripts}
        loading={scriptsLoading}
        onLoad={() => {
          setScriptsLoading(true)
          void loadPackageScripts().finally(() => setScriptsLoading(false))
        }}
        onPick={(script) => {
          void handlePickScript(script)
        }}
      />
    </>
  )
}
