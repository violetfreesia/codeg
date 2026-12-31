"use client"

import { RefreshCw } from "lucide-react"
import { Button } from "@/components/ui/button"
import { useRunConfigMessages } from "../lib/messages"
import type { RunConfigPackageScripts } from "../types"

interface NpmScriptPickerProps {
  scripts: RunConfigPackageScripts | null
  loading: boolean
  onLoad: () => void
  onSelect: (scriptName: string) => void
  value: string
}

export function NpmScriptPicker({
  scripts,
  loading,
  onLoad,
  onSelect,
  value,
}: NpmScriptPickerProps) {
  const { m } = useRunConfigMessages()
  const list = scripts?.scripts ?? []
  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs font-medium">
          {m("dialog.scriptNameLabel")}
        </span>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="h-7 px-2 text-xs"
          onClick={onLoad}
          disabled={loading}
        >
          <RefreshCw className="h-3 w-3" />
          {loading ? m("dialog.loadingScripts") : m("dialog.loadScripts")}
        </Button>
      </div>
      <select
        className="h-8 w-full rounded-md border border-input bg-background px-2 text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
        value={list.some((script) => script.name === value) ? value : ""}
        onChange={(event) => {
          if (event.target.value) onSelect(event.target.value)
        }}
      >
        <option value="">
          {list.length === 0 ? m("dialog.noScriptsFound") : "—"}
        </option>
        {list.map((script) => (
          <option key={script.name} value={script.name}>
            {script.name}
          </option>
        ))}
      </select>
    </div>
  )
}
