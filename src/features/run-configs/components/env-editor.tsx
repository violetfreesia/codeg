"use client"

import { useState } from "react"
import { Plus, Trash2 } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import {
  parseDotEnv,
  validateEnvRows,
  type EnvRowError,
} from "../lib/run-configs"
import { useRunConfigMessages } from "../lib/messages"
import type { RunConfigEnvVar } from "../types"

interface EnvEditorProps {
  env: RunConfigEnvVar[]
  onChange: (env: RunConfigEnvVar[]) => void
}

function errorText(
  error: EnvRowError,
  m: ReturnType<typeof useRunConfigMessages>["m"]
) {
  switch (error) {
    case "required":
      return m("dialog.envErrorRequired")
    case "invalid":
      return m("dialog.envErrorInvalid")
    case "duplicate":
      return m("dialog.envErrorDuplicate")
  }
}

export function EnvEditor({ env, onChange }: EnvEditorProps) {
  const { m } = useRunConfigMessages()
  const [dotEnvOpen, setDotEnvOpen] = useState(false)
  const [dotEnvText, setDotEnvText] = useState("")
  const errors = validateEnvRows(env)

  const updateRow = (index: number, patch: Partial<RunConfigEnvVar>) => {
    onChange(env.map((row, i) => (i === index ? { ...row, ...patch } : row)))
  }

  const removeRow = (index: number) => {
    onChange(env.filter((_, i) => i !== index))
  }

  const addRow = () => {
    onChange([...env, { key: "", value: "" }])
  }

  const importDotEnv = () => {
    const parsed = parseDotEnv(dotEnvText)
    if (parsed.length === 0) {
      setDotEnvOpen(false)
      return
    }
    const next = [...env]
    for (const row of parsed) {
      const existing = next.findIndex(
        (item) => item.key.trim() === row.key.trim()
      )
      if (existing >= 0)
        next[existing] = { ...next[existing], value: row.value }
      else next.push(row)
    }
    onChange(next)
    setDotEnvText("")
    setDotEnvOpen(false)
  }

  return (
    <div className="space-y-2">
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs font-medium">{m("dialog.envLabel")}</span>
        <div className="flex items-center gap-1">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="h-7 px-2 text-xs"
            onClick={() => setDotEnvOpen((prev) => !prev)}
          >
            {m("dialog.importDotEnv")}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="h-7 px-2 text-xs"
            onClick={addRow}
          >
            <Plus className="h-3 w-3" />
            {m("dialog.addEnv")}
          </Button>
        </div>
      </div>

      {dotEnvOpen ? (
        <div className="space-y-2 rounded-lg border bg-muted/30 p-2">
          <textarea
            value={dotEnvText}
            onChange={(event) => setDotEnvText(event.target.value)}
            placeholder={m("dialog.dotEnvPlaceholder")}
            rows={4}
            className="w-full resize-y rounded-md border border-input bg-background px-2 py-1.5 font-mono text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
          />
          <div className="flex justify-end gap-2">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="h-7 px-2 text-xs"
              onClick={() => setDotEnvOpen(false)}
            >
              {m("dialog.cancelImport")}
            </Button>
            <Button
              type="button"
              size="sm"
              className="h-7 px-2 text-xs"
              onClick={importDotEnv}
            >
              {m("dialog.importButton")}
            </Button>
          </div>
        </div>
      ) : null}

      {env.length === 0 ? null : (
        <div className="space-y-1.5">
          <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1.4fr)_1.5rem] gap-1.5 text-2xs text-muted-foreground">
            <span>{m("dialog.envKey")}</span>
            <span>{m("dialog.envValue")}</span>
            <span />
          </div>
          {env.map((row, index) => {
            const error = errors[index]
            return (
              <div key={index} className="space-y-1">
                <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1.4fr)_1.5rem] items-center gap-1.5">
                  <Input
                    value={row.key}
                    onChange={(event) =>
                      updateRow(index, { key: event.target.value })
                    }
                    className="h-8 font-mono text-xs"
                    placeholder="API_URL"
                    aria-invalid={error ? true : undefined}
                  />
                  <Input
                    value={row.value}
                    onChange={(event) =>
                      updateRow(index, { value: event.target.value })
                    }
                    className="h-8 font-mono text-xs"
                    placeholder="http://localhost:8080"
                  />
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="h-7 w-7 text-muted-foreground hover:text-destructive"
                    onClick={() => removeRow(index)}
                    title={m("dialog.removeEnv")}
                    aria-label={m("dialog.removeEnv")}
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </Button>
                </div>
                {error ? (
                  <p className="text-2xs text-destructive">
                    {errorText(error, m)}
                  </p>
                ) : null}
              </div>
            )
          })}
        </div>
      )}
    </div>
  )
}
