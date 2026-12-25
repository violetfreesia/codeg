"use client"

import { RefreshCw } from "lucide-react"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { useRunConfigMessages } from "../lib/messages"
import type { RunConfigPackageScript, RunConfigPackageScripts } from "../types"

interface PackageScriptsDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  scripts: RunConfigPackageScripts | null
  loading: boolean
  onLoad: () => void
  onPick: (script: RunConfigPackageScript) => void
}

export function PackageScriptsDialog({
  open,
  onOpenChange,
  scripts,
  loading,
  onLoad,
  onPick,
}: PackageScriptsDialogProps) {
  const { m } = useRunConfigMessages()
  const list = scripts?.scripts ?? []
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{m("scriptsDialog.title")}</DialogTitle>
        </DialogHeader>
        <div className="space-y-2">
          <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
            <span>
              {scripts
                ? m("scriptsDialog.packageManager", {
                    pm: scripts.packageManager,
                  })
                : ""}
            </span>
            <Button
              variant="ghost"
              size="sm"
              className="h-7 px-2 text-xs"
              onClick={onLoad}
              disabled={loading}
            >
              <RefreshCw className="h-3 w-3" />
              {m("scriptsDialog.refresh")}
            </Button>
          </div>
          {list.length === 0 ? (
            <p className="py-6 text-center text-xs text-muted-foreground">
              {loading ? m("dialog.loadingScripts") : m("scriptsDialog.empty")}
            </p>
          ) : (
            <div className="max-h-72 space-y-1 overflow-y-auto">
              {list.map((script) => (
                <button
                  key={script.name}
                  type="button"
                  className="flex w-full items-center justify-between gap-3 rounded-md border px-3 py-2 text-left text-xs hover:bg-muted/50"
                  onClick={() => {
                    onPick(script)
                    onOpenChange(false)
                  }}
                >
                  <span className="truncate font-medium">{script.name}</span>
                  <span className="truncate font-mono text-2xs text-muted-foreground">
                    {script.command}
                  </span>
                </button>
              ))}
            </div>
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}
