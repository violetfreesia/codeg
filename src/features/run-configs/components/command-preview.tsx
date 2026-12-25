"use client"

import type { RunConfiguration } from "../types"
import { buildCommandPreview, projectNameFromDir } from "../lib/run-configs"
import { useRunConfigMessages } from "../lib/messages"

interface CommandPreviewProps {
  config: Pick<
    RunConfiguration,
    | "kind"
    | "command"
    | "args"
    | "workingDir"
    | "env"
    | "packageManager"
    | "compound"
  >
  folderPath: string
  detectedPackageManager?: string | null
}

export function CommandPreview({
  config,
  folderPath,
  detectedPackageManager,
}: CommandPreviewProps) {
  const { m } = useRunConfigMessages()
  if (config.kind === "compound") {
    const count = config.compound.configs.length
    return (
      <div className="flex min-w-0 items-center gap-2 font-mono text-xs text-muted-foreground">
        <span className="shrink-0 text-foreground/80">
          {m("dialog.previewLabel")}
        </span>
        <span className="truncate">
          {m("dialog.previewCompound", { count })} ·{" "}
          {config.compound.parallel
            ? m("dialog.previewCompoundParallel")
            : m("dialog.previewCompoundSequential")}
        </span>
      </div>
    )
  }
  const ctx = {
    projectDir: folderPath,
    projectName: projectNameFromDir(folderPath),
  }
  const preview = buildCommandPreview(config, ctx, detectedPackageManager)
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-x-4 gap-y-1 font-mono text-xs text-muted-foreground">
      <span className="shrink-0 text-foreground/80">
        {m("dialog.previewLabel")}
      </span>
      <span
        className="min-w-0 flex-1 truncate text-foreground"
        title={preview.command}
      >
        {preview.command || "—"}
      </span>
      <span className="shrink-0 truncate" title={preview.cwd}>
        {m("dialog.previewCwd")}: {preview.cwd || "—"}
      </span>
      <span className="shrink-0 tabular-nums">
        {m("dialog.previewEnv", { count: preview.envCount })}
      </span>
    </div>
  )
}
