"use client"

import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { Copy, Loader2, Plus, Save, Trash2 } from "lucide-react"
import { useRunConfigMessages } from "../lib/messages"
import { isDesktop } from "@/lib/transport"
import { toErrorMessage } from "@/lib/app-error"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Switch } from "@/components/ui/switch"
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
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  ResizableHandle,
  ResizablePanel,
  ResizablePanelGroup,
} from "@/components/ui/resizable"
import { BeforeLaunchEditor } from "./before-launch-editor"
import { CommandPreview } from "./command-preview"
import { CompoundEditor } from "./compound-editor"
import { RunConfigList } from "./config-list"
import { EnvEditor } from "./env-editor"
import { NpmScriptPicker } from "./npm-script-picker"
import {
  draftFromConfig,
  emptyRunConfigDraft,
  validateEnvRows,
} from "../lib/run-configs"
import type {
  RunConfigDraft,
  RunConfigKind,
  RunConfigPackageScripts,
  RunConfiguration,
} from "../types"

interface RunConfigDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  folderId: number
  folderPath: string
  configs: RunConfiguration[]
  packageScripts: RunConfigPackageScripts | null
  loadPackageScripts: (
    packageJson?: string | null
  ) => Promise<RunConfigPackageScripts | null>
  initialDraft?: RunConfigDraft | null
  initialSelectedId?: number | null
  onSave: (draft: RunConfigDraft) => Promise<RunConfiguration>
  onDelete: (id: number) => Promise<void>
  onReorder: (ids: number[]) => Promise<void>
}

export function RunConfigDialog({
  open,
  onOpenChange,
  folderPath,
  configs,
  packageScripts,
  loadPackageScripts,
  initialDraft,
  initialSelectedId,
  onSave,
  onDelete,
  onReorder,
}: RunConfigDialogProps) {
  const { m } = useRunConfigMessages()
  const [selectedId, setSelectedId] = useState<number | null>(null)
  const [draft, setDraft] = useState<RunConfigDraft>(emptyRunConfigDraft)
  const [searchQuery, setSearchQuery] = useState("")
  const [formError, setFormError] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  const [deleting, setDeleting] = useState(false)
  const [deleteTargetId, setDeleteTargetId] = useState<number | null>(null)
  const [loadingScripts, setLoadingScripts] = useState(false)
  const wasOpenRef = useRef(false)

  useEffect(() => {
    if (open && !wasOpenRef.current) {
      /* eslint-disable react-hooks/set-state-in-effect -- re-seed the form when the dialog opens */
      setFormError(null)
      setSearchQuery("")
      setDeleteTargetId(null)
      if (initialDraft) {
        setSelectedId(null)
        setDraft({ ...initialDraft })
      } else {
        const selected =
          configs.find((config) => config.id === initialSelectedId) ??
          configs[0] ??
          null
        setSelectedId(selected?.id ?? null)
        setDraft(selected ? draftFromConfig(selected) : emptyRunConfigDraft())
      }
      /* eslint-enable react-hooks/set-state-in-effect */
    }
    wasOpenRef.current = open
  }, [open, initialDraft, initialSelectedId, configs])

  useEffect(() => {
    if (!open || draft.kind !== "npm") return
    if (packageScripts) return
    void loadPackageScripts(draft.packageJson)
  }, [open, draft.kind, draft.packageJson, packageScripts, loadPackageScripts])

  const updateDraft = useCallback((patch: Partial<RunConfigDraft>) => {
    setFormError(null)
    setDraft((prev) => ({ ...prev, ...patch }))
  }, [])

  const filteredConfigs = useMemo(() => {
    const query = searchQuery.trim().toLowerCase()
    if (!query) return configs
    return configs.filter(
      (config) =>
        config.name.toLowerCase().includes(query) ||
        config.command.toLowerCase().includes(query)
    )
  }, [configs, searchQuery])

  const selectConfig = useCallback(
    (id: number) => {
      if (saving) return
      const config = configs.find((c) => c.id === id)
      if (!config) return
      setSelectedId(id)
      setDraft(draftFromConfig(config))
      setFormError(null)
    },
    [configs, saving]
  )

  const startNew = useCallback(() => {
    setSelectedId(null)
    setFormError(null)
    setDraft(emptyRunConfigDraft())
  }, [])

  const duplicate = useCallback(() => {
    setSelectedId(null)
    setFormError(null)
    setDraft((prev) => ({
      ...prev,
      id: null,
      name: prev.name.trim() ? `${prev.name.trim()} copy` : "",
      temporary: false,
    }))
  }, [])

  const envErrors = useMemo(() => validateEnvRows(draft.env), [draft.env])
  const envInvalid = Object.keys(envErrors).length > 0
  const nameMissing = !draft.name.trim()
  const commandMissing = draft.kind !== "compound" && !draft.command.trim()
  const saveDisabled =
    saving || deleting || nameMissing || commandMissing || envInvalid

  const handleSave = useCallback(async () => {
    if (saveDisabled) return
    setSaving(true)
    setFormError(null)
    try {
      const saved = await onSave({ ...draft, temporary: false })
      setSelectedId(saved.id)
      setDraft(draftFromConfig(saved))
    } catch (err) {
      setFormError(m("dialog.saveFailed", { error: toErrorMessage(err) }))
    } finally {
      setSaving(false)
    }
  }, [draft, m, onSave, saveDisabled])

  const deleteTarget = useMemo(
    () =>
      deleteTargetId === null
        ? null
        : (configs.find((config) => config.id === deleteTargetId) ?? null),
    [configs, deleteTargetId]
  )

  const handleDelete = useCallback(async () => {
    if (deleteTargetId === null) return
    const target = deleteTargetId
    setDeleting(true)
    setFormError(null)
    try {
      await onDelete(target)
      const remaining = configs.filter((config) => config.id !== target)
      const next = remaining[0] ?? null
      setSelectedId(next?.id ?? null)
      setDraft(next ? draftFromConfig(next) : emptyRunConfigDraft())
      setDeleteTargetId(null)
    } catch (err) {
      setFormError(m("dialog.deleteFailed", { error: toErrorMessage(err) }))
      setDeleteTargetId(null)
    } finally {
      setDeleting(false)
    }
  }, [configs, deleteTargetId, m, onDelete])

  const handleReorder = useCallback(
    async (ids: number[]) => {
      try {
        await onReorder(ids)
      } catch (err) {
        setFormError(m("dialog.orderFailed", { error: toErrorMessage(err) }))
      }
    },
    [m, onReorder]
  )

  const reloadScripts = useCallback(async () => {
    setLoadingScripts(true)
    try {
      await loadPackageScripts(draft.packageJson)
    } finally {
      setLoadingScripts(false)
    }
  }, [draft.packageJson, loadPackageScripts])

  const kindLabel = (kind: RunConfigKind) =>
    kind === "npm"
      ? m("dialog.kindNpm")
      : kind === "compound"
        ? m("dialog.kindCompound")
        : m("dialog.kindShell")

  const beforeLaunchCandidates = useMemo(
    () => configs.filter((config) => config.id !== draft.id),
    [configs, draft.id]
  )

  const formErrorText = nameMissing
    ? m("dialog.formNameRequired")
    : commandMissing
      ? m("dialog.formCommandRequired")
      : envInvalid
        ? m("dialog.formEnvInvalid")
        : formError

  return (
    <>
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent className="flex h-[min(47.5rem,calc(100vh-4rem))] max-w-[min(61.25rem,calc(100vw-2rem))] flex-col gap-0 overflow-hidden p-0 sm:max-w-5xl">
          <DialogHeader className="border-b px-4 py-3">
            <DialogTitle>{m("dialog.title")}</DialogTitle>
          </DialogHeader>

          <div className="min-h-0 min-w-0 flex-1 p-3">
            <ResizablePanelGroup
              direction="horizontal"
              className="h-full min-h-0 min-w-0"
            >
              <ResizablePanel defaultSize={36} minSize={22}>
                <div className="flex h-full min-h-0 min-w-0 flex-col overflow-hidden rounded-lg border bg-card lg:rounded-r-none">
                  <div className="space-y-2.5 border-b p-3">
                    <div className="flex items-center gap-2">
                      <Input
                        value={searchQuery}
                        onChange={(event) => setSearchQuery(event.target.value)}
                        placeholder={m("dialog.searchPlaceholder")}
                      />
                      <Button
                        size="sm"
                        onClick={startNew}
                        disabled={saving}
                        title={m("dialog.newConfiguration")}
                      >
                        <Plus className="h-3.5 w-3.5" />
                        {m("dialog.newConfiguration")}
                      </Button>
                    </div>
                  </div>

                  <div className="min-h-0 flex-1 overflow-y-auto p-2">
                    {filteredConfigs.length === 0 ? (
                      <div className="flex h-full items-center justify-center px-4 text-center text-xs text-muted-foreground">
                        {configs.length === 0
                          ? m("dialog.empty")
                          : m("dialog.noResults")}
                      </div>
                    ) : (
                      <RunConfigList
                        configs={filteredConfigs}
                        selectedId={selectedId}
                        onSelect={selectConfig}
                        onReorder={(ids) => {
                          void handleReorder(ids)
                        }}
                        dragDisabled={saving || searchQuery.trim().length > 0}
                      />
                    )}
                  </div>
                </div>
              </ResizablePanel>

              <ResizableHandle withHandle />

              <ResizablePanel defaultSize={64} minSize={38}>
                <div className="flex h-full min-h-0 min-w-0 flex-col overflow-hidden rounded-lg border bg-card lg:rounded-l-none lg:border-l-0">
                  <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-4">
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0 flex-1 space-y-1.5">
                        <Label htmlFor="run-config-name" className="text-xs">
                          {m("dialog.nameLabel")}
                        </Label>
                        <Input
                          id="run-config-name"
                          value={draft.name}
                          onChange={(event) =>
                            updateDraft({ name: event.target.value })
                          }
                          aria-invalid={nameMissing ? true : undefined}
                        />
                      </div>
                      {draft.temporary ? (
                        <span className="mt-5 shrink-0 rounded bg-muted px-1.5 py-0.5 text-2xs text-muted-foreground">
                          {m("dialog.temporaryBadge")}
                        </span>
                      ) : null}
                    </div>
                    {draft.temporary ? (
                      <p className="-mt-2 text-2xs text-muted-foreground">
                        {m("dialog.temporaryHint")}
                      </p>
                    ) : null}

                    <div className="space-y-1.5">
                      <Label className="text-xs">{m("dialog.typeLabel")}</Label>
                      <div className="flex gap-1">
                        {(["shell", "npm", "compound"] as const).map((kind) => (
                          <button
                            key={kind}
                            type="button"
                            onClick={() => updateDraft({ kind })}
                            className={`h-8 rounded-md border px-3 text-xs transition-colors ${
                              draft.kind === kind
                                ? "border-primary/60 bg-primary/5 font-medium text-foreground"
                                : "border-input text-muted-foreground hover:bg-muted/50 hover:text-foreground"
                            }`}
                          >
                            {kindLabel(kind)}
                          </button>
                        ))}
                      </div>
                    </div>

                    {draft.kind === "shell" ? (
                      <>
                        <div className="space-y-1.5">
                          <Label
                            htmlFor="run-config-command"
                            className="text-xs"
                          >
                            {m("dialog.commandLabel")}
                          </Label>
                          <textarea
                            id="run-config-command"
                            value={draft.command}
                            onChange={(event) =>
                              updateDraft({ command: event.target.value })
                            }
                            placeholder={m("dialog.commandPlaceholder")}
                            rows={2}
                            className="w-full resize-y rounded-md border border-input bg-input/30 px-3 py-2 font-mono text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                            aria-invalid={commandMissing ? true : undefined}
                          />
                        </div>
                        <div className="space-y-1.5">
                          <Label className="text-xs">
                            {m("dialog.argsLabel")}
                          </Label>
                          <Input
                            value={draft.args}
                            onChange={(event) =>
                              updateDraft({ args: event.target.value })
                            }
                            placeholder={m("dialog.argsPlaceholder")}
                            className="font-mono text-xs"
                          />
                        </div>
                      </>
                    ) : null}

                    {draft.kind === "npm" ? (
                      <>
                        <div className="space-y-1.5">
                          <Label className="text-xs">
                            {m("dialog.packageManagerLabel")}
                          </Label>
                          <select
                            className="h-8 w-full rounded-md border border-input bg-background px-2 text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                            value={draft.packageManager ?? "auto"}
                            onChange={(event) =>
                              updateDraft({
                                packageManager:
                                  event.target.value === "auto"
                                    ? null
                                    : event.target.value,
                              })
                            }
                          >
                            <option value="auto">
                              {m("dialog.packageManagerAuto")}
                            </option>
                            {["pnpm", "npm", "yarn", "bun"].map((pm) => (
                              <option key={pm} value={pm}>
                                {pm}
                              </option>
                            ))}
                          </select>
                        </div>
                        <div className="space-y-1.5">
                          <Label className="text-xs">
                            {m("dialog.packageJsonLabel")}
                          </Label>
                          <Input
                            value={draft.packageJson ?? ""}
                            onChange={(event) =>
                              updateDraft({
                                packageJson: event.target.value || null,
                              })
                            }
                            placeholder={m("dialog.packageJsonPlaceholder")}
                            className="font-mono text-xs"
                          />
                        </div>
                        <NpmScriptPicker
                          scripts={packageScripts}
                          loading={loadingScripts}
                          value={draft.command}
                          onLoad={() => {
                            void reloadScripts()
                          }}
                          onSelect={(scriptName) =>
                            updateDraft({ command: scriptName })
                          }
                        />
                        <div className="space-y-1.5">
                          <Label className="text-xs">
                            {m("dialog.scriptNameLabel")}
                          </Label>
                          <Input
                            value={draft.command}
                            onChange={(event) =>
                              updateDraft({ command: event.target.value })
                            }
                            placeholder={m("dialog.scriptPlaceholder")}
                            className="font-mono text-xs"
                            aria-invalid={commandMissing ? true : undefined}
                          />
                        </div>
                        <div className="space-y-1.5">
                          <Label className="text-xs">
                            {m("dialog.argsLabel")}
                          </Label>
                          <Input
                            value={draft.args}
                            onChange={(event) =>
                              updateDraft({ args: event.target.value })
                            }
                            placeholder={m("dialog.argsPlaceholder")}
                            className="font-mono text-xs"
                          />
                        </div>
                      </>
                    ) : null}

                    {draft.kind === "compound" ? (
                      <CompoundEditor
                        value={draft.compound}
                        candidates={beforeLaunchCandidates}
                        onChange={(compound) => updateDraft({ compound })}
                      />
                    ) : (
                      <div className="space-y-1.5">
                        <Label className="text-xs">
                          {m("dialog.workingDirLabel")}
                        </Label>
                        <Input
                          value={draft.workingDir}
                          onChange={(event) =>
                            updateDraft({ workingDir: event.target.value })
                          }
                          placeholder="$PROJECT_DIR$"
                          className="font-mono text-xs"
                        />
                        <p className="text-2xs text-muted-foreground">
                          {m("dialog.workingDirHint")}
                        </p>
                      </div>
                    )}

                    <div className="border-t pt-3">
                      <EnvEditor
                        env={draft.env}
                        onChange={(env) => updateDraft({ env })}
                      />
                    </div>

                    <div className="border-t pt-3">
                      <BeforeLaunchEditor
                        value={draft.beforeLaunch}
                        candidates={beforeLaunchCandidates}
                        onChange={(beforeLaunch) =>
                          updateDraft({ beforeLaunch })
                        }
                      />
                    </div>

                    <div className="space-y-3 border-t pt-3">
                      <span className="text-xs font-medium">
                        {m("dialog.optionsLabel")}
                      </span>
                      <div className="flex items-start justify-between gap-3">
                        <div className="space-y-0.5">
                          <Label className="text-xs">
                            {m("dialog.allowParallelLabel")}
                          </Label>
                          <p className="text-2xs text-muted-foreground">
                            {m("dialog.allowParallelHint")}
                          </p>
                        </div>
                        <Switch
                          checked={draft.allowParallel}
                          onCheckedChange={(checked) =>
                            updateDraft({ allowParallel: checked })
                          }
                        />
                      </div>
                      <div className="flex items-start justify-between gap-3">
                        <div className="space-y-0.5">
                          <Label className="text-xs">
                            {m("dialog.openToolWindowLabel")}
                          </Label>
                          <p className="text-2xs text-muted-foreground">
                            {m("dialog.openToolWindowHint")}
                          </p>
                        </div>
                        <Switch
                          checked={draft.openToolWindow}
                          onCheckedChange={(checked) =>
                            updateDraft({ openToolWindow: checked })
                          }
                        />
                      </div>
                      {isDesktop() ? (
                        <div className="flex items-start justify-between gap-3">
                          <div className="space-y-0.5">
                            <Label className="text-xs">
                              {m("dialog.runLocalLabel")}
                            </Label>
                            <p className="text-2xs text-muted-foreground">
                              {m("dialog.runLocalHint")}
                            </p>
                          </div>
                          <Switch
                            checked={draft.runLocal}
                            onCheckedChange={(checked) =>
                              updateDraft({ runLocal: checked })
                            }
                          />
                        </div>
                      ) : null}
                      <div className="flex items-start justify-between gap-3">
                        <div className="space-y-0.5">
                          <Label className="text-xs">
                            {m("dialog.globalLabel")}
                          </Label>
                          <p className="text-2xs text-muted-foreground">
                            {m("dialog.globalHint")}
                          </p>
                        </div>
                        <Switch
                          checked={draft.global}
                          onCheckedChange={(checked) =>
                            updateDraft({ global: checked })
                          }
                        />
                      </div>
                    </div>
                  </div>

                  <div className="space-y-2 border-t px-4 py-2.5">
                    <CommandPreview
                      config={draft}
                      folderPath={folderPath}
                      detectedPackageManager={
                        packageScripts?.packageManager ?? null
                      }
                    />
                    {formErrorText ? (
                      <div className="rounded-md border border-destructive/40 bg-destructive/10 px-3 py-1.5 text-xs text-destructive">
                        {formErrorText}
                      </div>
                    ) : null}
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-1">
                        <Button
                          size="sm"
                          variant="outline"
                          onClick={duplicate}
                          disabled={saving}
                        >
                          <Copy className="h-3.5 w-3.5" />
                          {m("dialog.duplicate")}
                        </Button>
                        <Button
                          size="sm"
                          variant="outline"
                          onClick={() => setDeleteTargetId(draft.id)}
                          disabled={deleting || saving || draft.id === null}
                          className="text-red-500 hover:text-red-500"
                        >
                          {deleting ? (
                            <Loader2 className="h-3.5 w-3.5 animate-spin" />
                          ) : (
                            <Trash2 className="h-3.5 w-3.5" />
                          )}
                          {m("dialog.delete")}
                        </Button>
                      </div>
                      <Button
                        size="sm"
                        onClick={() => {
                          void handleSave()
                        }}
                        disabled={saveDisabled}
                      >
                        {saving ? (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" />
                        ) : (
                          <Save className="h-3.5 w-3.5" />
                        )}
                        {m("dialog.save")}
                      </Button>
                    </div>
                  </div>
                </div>
              </ResizablePanel>
            </ResizablePanelGroup>
          </div>
        </DialogContent>
      </Dialog>

      <AlertDialog
        open={deleteTargetId !== null}
        onOpenChange={(nextOpen) => {
          if (!nextOpen && !deleting) setDeleteTargetId(null)
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {m("dialog.deleteConfirmTitle")}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {m("dialog.deleteConfirmMessage", {
                name: deleteTarget?.name ?? "",
              })}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel disabled={deleting}>
              {m("dialog.close")}
            </AlertDialogCancel>
            <AlertDialogAction
              onClick={(event) => {
                event.preventDefault()
                void handleDelete()
              }}
              disabled={deleting}
            >
              {deleting ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : null}
              {m("dialog.deleteConfirmAction")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}
