"use client"

import { useCallback, useEffect, useState } from "react"
import { Loader2, Play } from "lucide-react"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { useRunConfigMessages } from "../lib/messages"

interface QuickRunDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  onRun: (command: string, workingDir: string) => Promise<void>
}

export function QuickRunDialog({
  open,
  onOpenChange,
  onRun,
}: QuickRunDialogProps) {
  const { m } = useRunConfigMessages()
  const [command, setCommand] = useState("")
  const [workingDir, setWorkingDir] = useState("")
  const [error, setError] = useState<string | null>(null)
  const [running, setRunning] = useState(false)

  useEffect(() => {
    if (open) {
      // eslint-disable-next-line react-hooks/set-state-in-effect -- reset form when the dialog opens
      setCommand("")
      setWorkingDir("")
      setError(null)
      setRunning(false)
    }
  }, [open])

  const submit = useCallback(async () => {
    if (!command.trim()) {
      setError(m("quickRun.commandRequired"))
      return
    }
    setRunning(true)
    setError(null)
    try {
      await onRun(command.trim(), workingDir.trim())
      onOpenChange(false)
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setRunning(false)
    }
  }, [command, m, onOpenChange, onRun, workingDir])

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{m("quickRun.title")}</DialogTitle>
        </DialogHeader>
        <div className="space-y-3">
          <div className="space-y-1.5">
            <Label htmlFor="quick-run-command" className="text-xs">
              {m("quickRun.commandLabel")}
            </Label>
            <Input
              id="quick-run-command"
              value={command}
              onChange={(event) => setCommand(event.target.value)}
              placeholder={m("quickRun.commandPlaceholder")}
              className="font-mono text-xs"
              autoFocus
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault()
                  void submit()
                }
              }}
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="quick-run-cwd" className="text-xs">
              {m("quickRun.workingDirLabel")}
            </Label>
            <Input
              id="quick-run-cwd"
              value={workingDir}
              onChange={(event) => setWorkingDir(event.target.value)}
              placeholder="$PROJECT_DIR$"
              className="font-mono text-xs"
            />
          </div>
          {error ? <p className="text-xs text-destructive">{error}</p> : null}
          <div className="flex justify-end gap-2">
            <Button
              variant="outline"
              size="sm"
              onClick={() => onOpenChange(false)}
              disabled={running}
            >
              {m("quickRun.cancel")}
            </Button>
            <Button size="sm" onClick={() => void submit()} disabled={running}>
              {running ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Play className="h-3.5 w-3.5" />
              )}
              {m("quickRun.run")}
            </Button>
          </div>
        </div>
      </DialogContent>
    </Dialog>
  )
}
