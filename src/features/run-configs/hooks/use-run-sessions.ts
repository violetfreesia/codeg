"use client"

import { useCallback, useEffect, useMemo, useRef } from "react"
import { toast } from "sonner"
import { useActiveFolder } from "@/contexts/active-folder-context"
import { useTerminalContext } from "@/contexts/terminal-context"
import { toErrorMessage } from "@/lib/app-error"
import { getRemoteHostName } from "@/lib/local-command"
import { getTransport, isDesktop, isRemoteDesktopMode } from "@/lib/transport"
import {
  commandLinkKey,
  resolveLiveCommandTerminalId,
  useCommandTerminalLinkStore,
} from "@/stores/command-terminal-link-store"
import { terminalSnapshot, terminalStop } from "@/lib/api"
import { getRunConfigPackageScripts, runConfigRunLocal } from "../api"
import { useRunConfigMessages } from "../lib/messages"
import { planBeforeLaunch, planCompound } from "../lib/run-orchestrator"
import {
  buildCommandPreview,
  projectNameFromDir,
  resolveEnv,
} from "../lib/run-configs"
import {
  resolveSessionExit,
  useRunSessionStore,
  waitForSessionExit,
} from "../lib/session-store"
import type { RunConfiguration } from "../types"

const EMPTY_TABS: never[] = []
const EMPTY_TERMINALS = new Set<string>()
const LOCAL_RUN_SENTINEL = "__local__"

interface UseRunSessionsOptions {
  detectedPackageManager?: string | null
}

export function useRunSessions(
  configs: RunConfiguration[],
  options: UseRunSessionsOptions = {}
) {
  const { m } = useRunConfigMessages()
  const { activeFolder } = useActiveFolder()
  const folderId = activeFolder?.id ?? 0
  const folderPath = activeFolder?.path ?? ""
  const terminal = useTerminalContext()
  const tabs = terminal.tabs ?? EMPTY_TABS
  const exitedTerminals = terminal.exitedTerminals ?? EMPTY_TERMINALS
  const createRunTerminal = terminal.createRunTerminal
  const terminalOpen = terminal.isOpen
  const toggleTerminal = terminal.toggle
  const switchTerminal = terminal.switchTerminal
  const links = useCommandTerminalLinkStore((s) => s.links)
  const setLink = useCommandTerminalLinkStore((s) => s.setLink)
  const clearLink = useCommandTerminalLinkStore((s) => s.clearLink)
  const pruneTerminals = useCommandTerminalLinkStore((s) => s.pruneTerminals)
  const sessions = useRunSessionStore((s) => s.sessions)
  const exitCodes = useRunSessionStore((s) => s.exitCodes)
  const addSession = useRunSessionStore((s) => s.addSession)
  const removeSessionsForTerminals = useRunSessionStore(
    (s) => s.removeSessionsForTerminals
  )
  const configsRef = useRef(configs)
  const folderIdRef = useRef(folderId)
  const folderPathRef = useRef(folderPath)
  useEffect(() => {
    configsRef.current = configs
    folderIdRef.current = folderId
    folderPathRef.current = folderPath
  }, [configs, folderId, folderPath])

  const isTerminalLive = useCallback(
    (terminalId: string) =>
      !exitedTerminals.has(terminalId) &&
      tabs.some((tab) => tab.id === terminalId),
    [exitedTerminals, tabs]
  )

  useEffect(() => {
    if (exitedTerminals.size === 0) return
    pruneTerminals((termId) => exitedTerminals.has(termId))
  }, [exitedTerminals, pruneTerminals])

  useEffect(() => {
    const tabIds = new Set(tabs.map((tab) => tab.id))
    const closed = sessions
      .map((s) => s.terminalId)
      .filter((id) => !tabIds.has(id))
    if (closed.length > 0) removeSessionsForTerminals(closed)
    pruneTerminals((termId) => !tabIds.has(termId))
  }, [tabs, sessions, removeSessionsForTerminals, pruneTerminals])

  // Capture exit codes and resolve Before-launch waiters.
  const watchedIds = useMemo(() => {
    const ids = new Set<string>()
    for (const session of sessions) ids.add(session.terminalId)
    for (const tab of tabs) {
      if (tab.commandId !== undefined) ids.add(tab.id)
    }
    return [...ids].sort()
  }, [sessions, tabs])

  useEffect(() => {
    if (watchedIds.length === 0) return
    let disposed = false
    const unlisteners: (() => void)[] = []

    const recordExit = (terminalId: string) => {
      terminalSnapshot(terminalId)
        .then((snapshot) => {
          if (disposed) return
          resolveSessionExit(terminalId, snapshot.exit_code ?? null)
        })
        .catch(() => {
          if (!disposed) resolveSessionExit(terminalId, null)
        })
    }

    for (const terminalId of watchedIds) {
      const existing = useRunSessionStore.getState().exitCodes[terminalId]
      if (exitedTerminals.has(terminalId) && existing === undefined) {
        recordExit(terminalId)
      }
      getTransport()
        .subscribe(`terminal://exit/${terminalId}`, () => {
          if (!disposed) recordExit(terminalId)
        })
        .then((unlisten) => {
          if (disposed) unlisten()
          else unlisteners.push(unlisten)
        })
        .catch(() => {})
    }
    return () => {
      disposed = true
      for (const unlisten of unlisteners) unlisten()
    }
  }, [watchedIds, exitedTerminals])

  // Stay in sync with run-config sessions started/stopped by the backend
  // (e.g. via the `run_config` MCP tool).
  useEffect(() => {
    if (!folderId) return
    let disposed = false
    const unlisteners: (() => void)[] = []

    getTransport()
      .subscribe("run-configs://session-started", (raw: unknown) => {
        if (disposed || !raw || typeof raw !== "object") return
        const p = raw as {
          terminalId?: string
          configId?: number
          folderId?: number
          rootConfigId?: number
          parentCompoundId?: number | null
          name?: string
          kind?: RunConfiguration["kind"]
          startedAt?: number
        }
        if (
          !p.terminalId ||
          p.configId == null ||
          p.folderId !== folderId
        ) {
          return
        }
        setLink(commandLinkKey(folderId, p.configId), p.terminalId)
        addSession({
          terminalId: p.terminalId,
          configId: p.configId,
          folderId,
          name: p.name || `Run #${p.configId}`,
          kind: p.kind ?? "shell",
          rootConfigId: p.rootConfigId ?? p.configId,
          parentCompoundId: p.parentCompoundId ?? undefined,
          startedAt: p.startedAt ?? Date.now(),
        })
      })
      .then((fn) => {
        if (disposed) fn()
        else unlisteners.push(fn)
      })
      .catch(() => {})

    getTransport()
      .subscribe("run-configs://session-stopped", (raw: unknown) => {
        if (disposed || !raw || typeof raw !== "object") return
        const p = raw as { folderId?: number; terminalIds?: string[] }
        if (p.folderId !== folderId || !Array.isArray(p.terminalIds)) return
        const stopped = new Set(p.terminalIds)
        const linksNow = useCommandTerminalLinkStore.getState().links
        for (const [linkKey, tid] of Object.entries(linksNow)) {
          if (stopped.has(tid)) clearLink(linkKey)
        }
      })
      .then((fn) => {
        if (disposed) fn()
        else unlisteners.push(fn)
      })
      .catch(() => {})

    return () => {
      disposed = true
      for (const fn of unlisteners) fn()
    }
  }, [addSession, clearLink, folderId, setLink])

  const runningConfigIds = useMemo(() => {
    const ids = new Set<number>()
    if (!folderId) return ids
    for (const config of configs) {
      const live = resolveLiveCommandTerminalId(
        links,
        commandLinkKey(folderId, config.id),
        isTerminalLive
      )
      if (live) ids.add(config.id)
    }
    for (const session of sessions) {
      if (!isTerminalLive(session.terminalId)) continue
      ids.add(session.configId)
      if (session.parentCompoundId != null) {
        ids.add(session.parentCompoundId)
      }
      if (session.rootConfigId !== session.configId) {
        ids.add(session.rootConfigId)
      }
    }
    return ids
  }, [configs, folderId, isTerminalLive, links, sessions])

  const launchOne = useCallback(
    async (
      cfg: RunConfiguration,
      rootConfigId: number,
      parentCompoundId?: number
    ): Promise<string | null> => {
      if (!folderPathRef.current) {
        toast.error(m("errors.noActiveFolder"))
        return null
      }
      const projectDir = folderPathRef.current
      const ctx = {
        projectDir,
        projectName: projectNameFromDir(projectDir),
      }
      let detected = options.detectedPackageManager ?? null
      if (cfg.kind === "npm") {
        const pm = (cfg.packageManager ?? "").trim()
        if (!pm || pm === "auto") {
          try {
            const scripts = await getRunConfigPackageScripts(
              folderIdRef.current,
              cfg.packageJson
            )
            detected = scripts.packageManager
          } catch {
            /* fall back to npm */
          }
        }
      }
      const preview = buildCommandPreview(cfg, ctx, detected)
      const command = preview.command
      if (!command.trim()) {
        toast.error(m("errors.missingConfig"))
        return null
      }
      const cwd = preview.cwd
      const env = resolveEnv(cfg.env, ctx)

      if (cfg.runLocal) {
        if (!isDesktop()) {
          toast.error(m("errors.localUnavailable"))
          return null
        }
        const remote = isRemoteDesktopMode()
        try {
          await runConfigRunLocal({
            command,
            folderPath: projectDir,
            remoteHost: remote ? (getRemoteHostName() ?? "") : null,
            workingDir: remote ? null : cwd,
            env: Object.keys(env).length > 0 ? env : undefined,
          })
          return LOCAL_RUN_SENTINEL
        } catch (err) {
          toast.error(m("errors.localRunFailed"), {
            description: toErrorMessage(err),
          })
          return null
        }
      }

      const linkKey = commandLinkKey(folderIdRef.current, cfg.id)
      if (!cfg.allowParallel) {
        const existing = resolveLiveCommandTerminalId(
          useCommandTerminalLinkStore.getState().links,
          linkKey,
          (id) => !exitedTerminals.has(id) && tabs.some((tab) => tab.id === id)
        )
        if (existing) {
          if (!terminalOpen) toggleTerminal?.()
          switchTerminal?.(existing)
          return existing
        }
      }

      if (!createRunTerminal) return null
      const terminalId = await createRunTerminal({
        title: cfg.name,
        command,
        configId: cfg.id,
        folderId: folderIdRef.current,
        rootConfigId,
        workingDir: cwd,
        env: Object.keys(env).length > 0 ? env : undefined,
        kind: cfg.kind,
        parentCompoundId,
        open: cfg.openToolWindow,
      })
      if (!terminalId) return null
      setLink(linkKey, terminalId)
      addSession({
        terminalId,
        configId: cfg.id,
        folderId: folderIdRef.current,
        name: cfg.name,
        kind: cfg.kind,
        rootConfigId,
        parentCompoundId,
        startedAt: Date.now(),
      })
      return terminalId
    },
    [
      addSession,
      createRunTerminal,
      exitedTerminals,
      m,
      options.detectedPackageManager,
      setLink,
      switchTerminal,
      tabs,
      terminalOpen,
      toggleTerminal,
    ]
  )

  const waitForExit = useCallback(async (terminalId: string) => {
    const snapshot = await terminalSnapshot(terminalId).catch(() => null)
    if (snapshot && !snapshot.alive) {
      resolveSessionExit(terminalId, snapshot.exit_code ?? null)
      return snapshot.exit_code ?? null
    }
    return waitForSessionExit(terminalId)
  }, [])

  const runConfigWithBeforeLaunch = useCallback(
    async (
      cfg: RunConfiguration,
      rootConfigId: number,
      parentCompoundId?: number
    ): Promise<boolean> => {
      const all = configsRef.current
      const before = planBeforeLaunch(cfg, all)
      for (const pre of before) {
        const preTerminal = await launchOne(pre, rootConfigId, parentCompoundId)
        if (preTerminal === LOCAL_RUN_SENTINEL) continue
        if (!preTerminal) return false
        const code = await waitForExit(preTerminal)
        if (code !== 0) {
          toast.error(
            m("errors.beforeLaunchFailed", {
              name: pre.name,
              code: code ?? "?",
            })
          )
          return false
        }
      }
      const terminalId = await launchOne(cfg, rootConfigId, parentCompoundId)
      return terminalId != null
    },
    [launchOne, m, waitForExit]
  )

  const run = useCallback(
    async (cfg: RunConfiguration): Promise<void> => {
      if (cfg.kind === "compound") {
        const all = configsRef.current
        const plan = planCompound(cfg, all)
        if (plan.items.length === 0) {
          toast.error(m("errors.compoundEmpty"))
          return
        }
        if (plan.parallel) {
          await Promise.all(
            plan.items.map((item) =>
              runConfigWithBeforeLaunch(item, cfg.id, cfg.id)
            )
          )
          return
        }
        for (const item of plan.items) {
          const ok = await runConfigWithBeforeLaunch(item, cfg.id, cfg.id)
          if (!ok) return
          // Sequential: wait for the last launched session of this member.
          const latest = [...useRunSessionStore.getState().sessions]
            .reverse()
            .find(
              (s) =>
                s.configId === item.id &&
                s.rootConfigId === cfg.id &&
                isTerminalLive(s.terminalId)
            )
          if (latest) {
            const code = await waitForExit(latest.terminalId)
            if (code !== 0) return
          }
        }
        return
      }
      await runConfigWithBeforeLaunch(cfg, cfg.id)
    },
    [isTerminalLive, m, runConfigWithBeforeLaunch, waitForExit]
  )

  const stop = useCallback(
    async (configId: number): Promise<void> => {
      const terminalIds = new Set<string>()
      const key = commandLinkKey(folderIdRef.current, configId)
      const linked = useCommandTerminalLinkStore.getState().links[key]
      if (linked) terminalIds.add(linked)
      for (const session of useRunSessionStore.getState().sessions) {
        if (
          session.configId === configId ||
          session.rootConfigId === configId
        ) {
          if (isTerminalLive(session.terminalId)) {
            terminalIds.add(session.terminalId)
          }
        }
      }
      const linksNow = useCommandTerminalLinkStore.getState().links
      for (const [linkKey, terminalId] of Object.entries(linksNow)) {
        if (terminalIds.has(terminalId)) clearLink(linkKey)
      }
      for (const terminalId of terminalIds) {
        try {
          await terminalStop(terminalId)
        } catch (err) {
          console.error("[run-configs] stop failed:", err)
        }
      }
    },
    [clearLink, isTerminalLive]
  )

  const rerun = useCallback(
    async (cfg: RunConfiguration): Promise<void> => {
      await stop(cfg.id)
      await run(cfg)
    },
    [run, stop]
  )

  const stopCompound = useCallback(
    async (compoundId: number): Promise<void> => {
      await stop(compoundId)
    },
    [stop]
  )

  return {
    sessions,
    exitCodes,
    runningConfigIds,
    run,
    stop,
    rerun,
    stopCompound,
  }
}
