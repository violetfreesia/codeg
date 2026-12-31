import { create } from "zustand"
import type { RunConfiguration } from "../types"

export interface RunSession {
  terminalId: string
  configId: number
  folderId: number
  name: string
  kind: RunConfiguration["kind"]
  /** The top-level configuration (or compound) that started this session. */
  rootConfigId: number
  parentCompoundId?: number
  startedAt: number
}

interface RunSessionState {
  sessions: RunSession[]
  exitCodes: Record<string, number | null>
  configsByFolder: Record<number, RunConfiguration[]>
  addSession: (session: RunSession) => void
  removeSessionsForTerminals: (terminalIds: string[]) => void
  setExitCode: (terminalId: string, code: number | null) => void
  clearExitCode: (terminalId: string) => void
  setFolderConfigs: (folderId: number, configs: RunConfiguration[]) => void
}

export const useRunSessionStore = create<RunSessionState>((set) => ({
  sessions: [],
  exitCodes: {},
  configsByFolder: {},
  addSession: (session) =>
    set((state) => {
      if (state.sessions.some((s) => s.terminalId === session.terminalId)) {
        return state
      }
      return { sessions: [...state.sessions, session] }
    }),
  removeSessionsForTerminals: (terminalIds) =>
    set((state) => {
      if (terminalIds.length === 0) return state
      const remove = new Set(terminalIds)
      const sessions = state.sessions.filter((s) => !remove.has(s.terminalId))
      if (sessions.length === state.sessions.length) return state
      return { sessions }
    }),
  setExitCode: (terminalId, code) =>
    set((state) => ({
      exitCodes: { ...state.exitCodes, [terminalId]: code },
    })),
  clearExitCode: (terminalId) =>
    set((state) => {
      if (!(terminalId in state.exitCodes)) return state
      const next = { ...state.exitCodes }
      delete next[terminalId]
      return { exitCodes: next }
    }),
  setFolderConfigs: (folderId, configs) =>
    set((state) => ({
      configsByFolder: { ...state.configsByFolder, [folderId]: configs },
    })),
}))

const exitWaiters = new Map<string, Array<(code: number | null) => void>>()

export function waitForSessionExit(terminalId: string): Promise<number | null> {
  const existing = useRunSessionStore.getState().exitCodes[terminalId]
  if (existing !== undefined) return Promise.resolve(existing)
  return new Promise((resolve) => {
    const list = exitWaiters.get(terminalId) ?? []
    list.push(resolve)
    exitWaiters.set(terminalId, list)
  })
}

export function resolveSessionExit(
  terminalId: string,
  code: number | null
): void {
  useRunSessionStore.getState().setExitCode(terminalId, code)
  const waiters = exitWaiters.get(terminalId)
  if (!waiters) return
  exitWaiters.delete(terminalId)
  for (const resolve of waiters) resolve(code)
}
