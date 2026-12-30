"use client"

import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { bootstrapFolderCommandsFromPackageJson } from "@/lib/api"
import { toErrorMessage } from "@/lib/app-error"
import { getTransport } from "@/lib/transport"
import {
  createRunConfig,
  deleteRunConfig,
  getRunConfigPackageScripts,
  listRunConfigs,
  reorderRunConfigs,
  updateRunConfig,
} from "../api"
import { RUN_CONFIG_GLOBAL_STORAGE_KEY } from "../config"
import {
  deleteGlobalRunConfig,
  getSelectedRunConfigId,
  isGlobalRunConfigId,
  listGlobalRunConfigs,
  reorderGlobalRunConfigs,
  saveGlobalRunConfig,
  setSelectedRunConfigId,
} from "../lib/global-store"
import { useRunSessionStore } from "../lib/session-store"
import type {
  RunConfigDraft,
  RunConfigInput,
  RunConfigPackageScripts,
  RunConfiguration,
} from "../types"

function draftToInput(draft: RunConfigDraft): RunConfigInput {
  return {
    name: draft.name.trim(),
    command: draft.command.trim(),
    runLocal: draft.runLocal,
    kind: draft.kind,
    args: draft.args,
    workingDir: draft.workingDir,
    env: draft.env
      .filter((row) => row.key.trim() || row.value.trim())
      .map((row) => ({ key: row.key.trim(), value: row.value })),
    allowParallel: draft.allowParallel,
    openToolWindow: draft.openToolWindow,
    packageManager: draft.packageManager ?? "",
    packageJson: draft.packageJson ?? "",
    beforeLaunch: draft.beforeLaunch,
    compound: draft.compound,
    temporary: draft.temporary,
  }
}

function globalPayload(draft: RunConfigDraft) {
  return {
    name: draft.name.trim(),
    command: draft.command.trim(),
    runLocal: draft.runLocal,
    kind: draft.kind,
    args: draft.args,
    workingDir: draft.workingDir,
    env: draft.env
      .filter((row) => row.key.trim() || row.value.trim())
      .map((row) => ({ key: row.key.trim(), value: row.value })),
    allowParallel: draft.allowParallel,
    openToolWindow: draft.openToolWindow,
    packageManager: draft.packageManager ?? "",
    packageJson: draft.packageJson ?? "",
    beforeLaunch: draft.beforeLaunch,
    compound: draft.compound,
    temporary: draft.temporary,
  }
}

export function useRunConfigs(folderId: number, folderPath: string) {
  const [folderConfigs, setFolderConfigs] = useState<RunConfiguration[]>([])
  const [globalConfigs, setGlobalConfigs] = useState<RunConfiguration[]>(() =>
    listGlobalRunConfigs()
  )
  const [selectedId, setSelectedIdState] = useState<number | null>(null)
  const [loading, setLoading] = useState(false)
  const [packageScripts, setPackageScripts] =
    useState<RunConfigPackageScripts | null>(null)
  const loadEpochRef = useRef(0)
  const setFolderConfigsInStore = useRunSessionStore((s) => s.setFolderConfigs)

  const refreshGlobal = useCallback(() => {
    setGlobalConfigs(listGlobalRunConfigs())
  }, [])

  const refresh = useCallback(async () => {
    if (!folderId) {
      setFolderConfigs([])
      return
    }
    const epoch = (loadEpochRef.current += 1)
    setLoading(true)
    try {
      if (folderPath) {
        await bootstrapFolderCommandsFromPackageJson(
          folderId,
          folderPath
        ).catch(() => {})
      }
      const list = await listRunConfigs(folderId)
      if (epoch !== loadEpochRef.current) return
      setFolderConfigs(list)
    } catch (err) {
      if (epoch !== loadEpochRef.current) return
      console.error("[run-configs] load failed:", err)
    } finally {
      if (epoch === loadEpochRef.current) setLoading(false)
    }
  }, [folderId, folderPath])

  useEffect(() => {
    if (!folderId) {
      /* eslint-disable react-hooks/set-state-in-effect -- reset on folder switch */
      setSelectedIdState(null)
      setFolderConfigs([])
      /* eslint-enable react-hooks/set-state-in-effect */
      return
    }
    setSelectedIdState(getSelectedRunConfigId(folderId))
    refreshGlobal()
    void refresh()
  }, [folderId, refresh, refreshGlobal])

  useEffect(() => {
    if (folderId) {
      // eslint-disable-next-line react-hooks/set-state-in-effect -- reset on folder switch
      setPackageScripts(null)
    }
  }, [folderId])

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key !== null && event.key !== RUN_CONFIG_GLOBAL_STORAGE_KEY) {
        return
      }
      refreshGlobal()
    }
    window.addEventListener("storage", onStorage)
    return () => window.removeEventListener("storage", onStorage)
  }, [refreshGlobal])

  useEffect(() => {
    const onFocus = () => {
      void refresh()
      refreshGlobal()
    }
    const onVisibility = () => {
      if (document.visibilityState === "visible") onFocus()
    }
    window.addEventListener("focus", onFocus)
    document.addEventListener("visibilitychange", onVisibility)
    return () => {
      window.removeEventListener("focus", onFocus)
      document.removeEventListener("visibilitychange", onVisibility)
    }
  }, [refresh, refreshGlobal])

  // Refresh immediately when an MCP tool creates/updates/deletes a run config.
  useEffect(() => {
    if (!folderId) return
    let cancelled = false
    let unlisten: (() => void) | null = null
    getTransport()
      .subscribe("run-configs://changed", (raw: unknown) => {
        if (cancelled) return
        const payload = raw as { folderId?: number } | null
        if (payload?.folderId == null || payload.folderId === folderId) {
          void refresh()
        }
      })
      .then((fn) => {
        if (cancelled) fn()
        else unlisten = fn
      })
      .catch(() => {})
    return () => {
      cancelled = true
      unlisten?.()
    }
  }, [folderId, refresh])

  const configs = useMemo(
    () => [...folderConfigs, ...globalConfigs],
    [folderConfigs, globalConfigs]
  )

  useEffect(() => {
    if (folderId) setFolderConfigsInStore(folderId, configs)
  }, [folderId, configs, setFolderConfigsInStore])

  const activeConfig = useMemo(
    () =>
      configs.find((config) => config.id === selectedId) ?? configs[0] ?? null,
    [configs, selectedId]
  )

  const select = useCallback(
    (id: number) => {
      if (folderId) setSelectedRunConfigId(folderId, id)
      setSelectedIdState(id)
    },
    [folderId]
  )

  const save = useCallback(
    async (draft: RunConfigDraft): Promise<RunConfiguration> => {
      let saved: RunConfiguration
      const wasGlobal = draft.id != null && isGlobalRunConfigId(draft.id)
      if (draft.global) {
        saved = saveGlobalRunConfig({
          id: wasGlobal ? draft.id : null,
          ...globalPayload(draft),
        })
        if (draft.id != null && !wasGlobal) {
          await deleteRunConfig(draft.id)
        }
      } else {
        if (draft.id != null && !wasGlobal) {
          saved = await updateRunConfig(draft.id, draftToInput(draft))
        } else {
          saved = await createRunConfig(folderId, draftToInput(draft))
          if (draft.id != null && wasGlobal) {
            deleteGlobalRunConfig(draft.id)
          }
        }
      }
      await refresh()
      refreshGlobal()
      if (folderId) setSelectedRunConfigId(folderId, saved.id)
      setSelectedIdState(saved.id)
      return saved
    },
    [folderId, refresh, refreshGlobal]
  )

  const remove = useCallback(
    async (id: number): Promise<void> => {
      if (isGlobalRunConfigId(id)) {
        deleteGlobalRunConfig(id)
      } else {
        await deleteRunConfig(id)
      }
      await refresh()
      refreshGlobal()
      setSelectedIdState((current) => {
        if (current !== id) return current
        const remaining = [
          ...folderConfigs.filter((c) => c.id !== id),
          ...globalConfigs.filter((c) => c.id !== id),
        ]
        const next = remaining[0]?.id ?? null
        if (folderId && next != null) setSelectedRunConfigId(folderId, next)
        return next
      })
    },
    [folderConfigs, folderId, globalConfigs, refresh, refreshGlobal]
  )

  const reorder = useCallback(
    async (ids: number[]): Promise<void> => {
      const folderIds = ids.filter((id) => !isGlobalRunConfigId(id))
      const globalIds = ids.filter((id) => isGlobalRunConfigId(id))
      if (globalIds.length > 1) reorderGlobalRunConfigs(globalIds)
      if (folderIds.length > 1 && folderId) {
        await reorderRunConfigs(folderId, folderIds)
      }
      await refresh()
      refreshGlobal()
    },
    [folderId, refresh, refreshGlobal]
  )

  const loadPackageScripts = useCallback(
    async (
      packageJson?: string | null
    ): Promise<RunConfigPackageScripts | null> => {
      if (!folderId) return null
      try {
        const result = await getRunConfigPackageScripts(folderId, packageJson)
        setPackageScripts(result)
        return result
      } catch (err) {
        console.error(
          "[run-configs] package scripts failed:",
          toErrorMessage(err)
        )
        return null
      }
    },
    [folderId]
  )

  return {
    configs,
    folderConfigs,
    globalConfigs,
    selectedId,
    activeConfig,
    loading,
    refresh,
    select,
    save,
    remove,
    reorder,
    packageScripts,
    loadPackageScripts,
  }
}
