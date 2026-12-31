"use client"

import { useCallback } from "react"
import { ArrowDownToLine, Eraser, RotateCw, Square } from "lucide-react"
import { Button } from "@/components/ui/button"
import { useActiveFolder } from "@/contexts/active-folder-context"
import {
  useTerminalContext,
  type TerminalTab,
} from "@/contexts/terminal-context"
import { terminalWrite } from "@/lib/api"
import { RUN_CONFIG_SCROLL_END_EVENT } from "../config"
import { useRunConfigMessages } from "../lib/messages"
import { useRunSessionStore } from "../lib/session-store"
import { useRunSessions } from "../hooks/use-run-sessions"

export function RunTabToolbar({ tab }: { tab: TerminalTab }) {
  const { m } = useRunConfigMessages()
  const { activeFolder } = useActiveFolder()
  const { exitedTerminals } = useTerminalContext()
  const exitCodes = useRunSessionStore((s) => s.exitCodes)
  const configsByFolder = useRunSessionStore((s) => s.configsByFolder)
  const configs = configsByFolder[tab.folderId] ?? []
  const configId = tab.run?.configId ?? tab.commandId
  const config = configs.find((item) => item.id === configId) ?? null
  const sessions = useRunSessions(configs)
  const isRunning = !exitedTerminals.has(tab.id)
  const exitCode = exitCodes[tab.id]

  const clear = useCallback(() => {
    terminalWrite(tab.id, "\x1b[2J\x1b[3J\x1b[H").catch(() => {})
  }, [tab.id])

  const scrollEnd = useCallback(() => {
    window.dispatchEvent(
      new CustomEvent(RUN_CONFIG_SCROLL_END_EVENT, {
        detail: { terminalId: tab.id },
      })
    )
  }, [tab.id])

  return (
    <div className="flex items-center gap-1">
      {exitCode !== undefined || !isRunning ? (
        <span className="px-1 text-2xs tabular-nums text-muted-foreground">
          {exitCode != null
            ? m("toolbar.exitCode", { code: exitCode })
            : m("toolbar.exited")}
        </span>
      ) : null}
      {config ? (
        <>
          <Button
            variant="ghost"
            size="icon"
            className="h-6 w-6"
            title={m("toolbar.rerun")}
            aria-label={m("toolbar.rerun")}
            onClick={() => void sessions.rerun(config)}
            disabled={!activeFolder}
          >
            <RotateCw className="h-3.5 w-3.5" />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            className="h-6 w-6 text-destructive"
            title={m("toolbar.stop")}
            aria-label={m("toolbar.stop")}
            onClick={() => void sessions.stop(config.id)}
            disabled={!isRunning}
          >
            <Square className="h-3.5 w-3.5" />
          </Button>
        </>
      ) : null}
      <Button
        variant="ghost"
        size="icon"
        className="h-6 w-6"
        title={m("toolbar.clear")}
        aria-label={m("toolbar.clear")}
        onClick={clear}
      >
        <Eraser className="h-3.5 w-3.5" />
      </Button>
      <Button
        variant="ghost"
        size="icon"
        className="h-6 w-6"
        title={m("toolbar.scrollEnd")}
        aria-label={m("toolbar.scrollEnd")}
        onClick={scrollEnd}
      >
        <ArrowDownToLine className="h-3.5 w-3.5" />
      </Button>
    </div>
  )
}
