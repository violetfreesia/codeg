"use client"

import { useEffect } from "react"
import { useShortcutSettings } from "@/hooks/use-shortcut-settings"
import { matchShortcutEvent } from "@/lib/keyboard-shortcuts"
import type { RunConfiguration } from "../types"

interface RunShortcutsOptions {
  activeConfig: RunConfiguration | null
  isRunning: boolean
  run: (config: RunConfiguration) => Promise<void>
  rerun: (config: RunConfiguration) => Promise<void>
  stop: (configId: number) => Promise<void>
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable) return true
  const tag = target.tagName
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT"
}

export function useRunShortcuts({
  activeConfig,
  isRunning,
  run,
  rerun,
  stop,
}: RunShortcutsOptions) {
  const { shortcuts } = useShortcutSettings()
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return
      if (isEditableTarget(event.target)) return
      if (document.querySelector('[role="dialog"][data-state="open"]')) return
      if (!activeConfig) return
      if (matchShortcutEvent(event, shortcuts.run_configuration)) {
        event.preventDefault()
        if (isRunning) void rerun(activeConfig)
        else void run(activeConfig)
        return
      }
      if (
        isRunning &&
        matchShortcutEvent(event, shortcuts.stop_run_configuration)
      ) {
        event.preventDefault()
        void stop(activeConfig.id)
      }
    }
    window.addEventListener("keydown", onKeyDown)
    return () => window.removeEventListener("keydown", onKeyDown)
  }, [activeConfig, isRunning, rerun, run, shortcuts, stop])
}
