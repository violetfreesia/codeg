"use client"

import { Trash2 } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Label } from "@/components/ui/label"
import { Switch } from "@/components/ui/switch"
import { useRunConfigMessages } from "../lib/messages"
import type { RunConfigCompound, RunConfiguration } from "../types"

interface CompoundEditorProps {
  value: RunConfigCompound
  candidates: RunConfiguration[]
  onChange: (value: RunConfigCompound) => void
}

export function CompoundEditor({
  value,
  candidates,
  onChange,
}: CompoundEditorProps) {
  const { m } = useRunConfigMessages()
  const available = candidates.filter(
    (config) => config.kind !== "compound" && !value.configs.includes(config.id)
  )
  return (
    <div className="space-y-3">
      <div className="space-y-2">
        <span className="text-xs font-medium">{m("dialog.compoundLabel")}</span>
        {value.configs.length === 0 ? (
          <p className="text-xs text-muted-foreground">
            {m("dialog.compoundEmpty")}
          </p>
        ) : (
          <div className="space-y-1.5">
            {value.configs.map((id) => {
              const config = candidates.find((c) => c.id === id)
              return (
                <div
                  key={id}
                  className="flex items-center justify-between gap-2 rounded-md border bg-muted/20 px-2 py-1.5 text-xs"
                >
                  <span className="min-w-0 truncate">
                    {config?.name ?? `#${id}`}
                  </span>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="h-6 w-6 shrink-0 text-muted-foreground hover:text-destructive"
                    onClick={() =>
                      onChange({
                        ...value,
                        configs: value.configs.filter((c) => c !== id),
                      })
                    }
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
          <select
            className="h-8 w-full rounded-md border border-input bg-background px-2 text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
            value=""
            onChange={(event) => {
              const id = Number(event.target.value)
              if (!Number.isSafeInteger(id)) return
              onChange({ ...value, configs: [...value.configs, id] })
            }}
          >
            <option value="">{m("dialog.addCompound")}</option>
            {available.map((config) => (
              <option key={config.id} value={config.id}>
                {config.name}
              </option>
            ))}
          </select>
        ) : null}
      </div>
      <div className="flex items-start justify-between gap-3">
        <Label className="text-xs">{m("dialog.parallelLabel")}</Label>
        <Switch
          checked={value.parallel}
          onCheckedChange={(checked) =>
            onChange({ ...value, parallel: checked })
          }
        />
      </div>
    </div>
  )
}
