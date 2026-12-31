"use client"

import { Plus, Trash2 } from "lucide-react"
import { Button } from "@/components/ui/button"
import { useRunConfigMessages } from "../lib/messages"
import type { RunConfigBeforeLaunch, RunConfiguration } from "../types"

interface BeforeLaunchEditorProps {
  value: RunConfigBeforeLaunch[]
  candidates: RunConfiguration[]
  onChange: (value: RunConfigBeforeLaunch[]) => void
}

export function BeforeLaunchEditor({
  value,
  candidates,
  onChange,
}: BeforeLaunchEditorProps) {
  const { m } = useRunConfigMessages()
  const selectedIds = new Set(value.map((item) => item.configId))
  const available = candidates.filter(
    (config) => !selectedIds.has(config.id) && config.kind !== "compound"
  )
  return (
    <div className="space-y-2">
      <span className="text-xs font-medium">
        {m("dialog.beforeLaunchLabel")}
      </span>
      {value.length === 0 ? (
        <p className="text-xs text-muted-foreground">
          {m("dialog.beforeLaunchEmpty")}
        </p>
      ) : (
        <div className="space-y-1.5">
          {value.map((item, index) => {
            const config = candidates.find((c) => c.id === item.configId)
            return (
              <div
                key={`${item.configId}-${index}`}
                className="flex items-center justify-between gap-2 rounded-md border bg-muted/20 px-2 py-1.5 text-xs"
              >
                <span className="min-w-0 truncate">
                  {config?.name ?? `#${item.configId}`}
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon"
                  className="h-6 w-6 shrink-0 text-muted-foreground hover:text-destructive"
                  onClick={() => onChange(value.filter((_, i) => i !== index))}
                  aria-label={m("dialog.removeEnv")}
                >
                  <Trash2 className="h-3 w-3" />
                </Button>
              </div>
            )
          })}
        </div>
      )}
      {available.length > 0 ? (
        <div className="flex items-center gap-2">
          <select
            className="h-8 min-w-0 flex-1 rounded-md border border-input bg-background px-2 text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            value=""
            onChange={(event) => {
              const id = Number(event.target.value)
              if (!Number.isSafeInteger(id)) return
              onChange([...value, { kind: "run_configuration", configId: id }])
            }}
          >
            <option value="">{m("dialog.addBeforeLaunch")}</option>
            {available.map((config) => (
              <option key={config.id} value={config.id}>
                {config.name}
              </option>
            ))}
          </select>
          <Plus className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
        </div>
      ) : null}
    </div>
  )
}
