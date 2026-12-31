import {
  RUN_CONFIG_GLOBAL_IMPORTED_KEY,
  RUN_CONFIG_GLOBAL_STORAGE_KEY,
  RUN_CONFIG_LEGACY_GLOBAL_KEY,
  RUN_CONFIG_LEGACY_SELECTED_PREFIX,
  RUN_CONFIG_SELECTED_PREFIX,
} from "../config"
import type { RunConfiguration } from "../types"

interface StoredGlobalRunConfig {
  id: number
  name: string
  command: string
  runLocal: boolean
  kind: RunConfiguration["kind"]
  args: string
  workingDir: string
  env: RunConfiguration["env"]
  allowParallel: boolean
  openToolWindow: boolean
  packageManager: string | null
  packageJson: string | null
  beforeLaunch: RunConfiguration["beforeLaunch"]
  compound: RunConfiguration["compound"]
  temporary: boolean
  createdAt: string
  updatedAt: string
}

interface StoredGlobalRunConfigs {
  lastId: number
  commands: StoredGlobalRunConfig[]
}

function emptyStore(): StoredGlobalRunConfigs {
  return { lastId: 0, commands: [] }
}

export function isGlobalRunConfigId(id: number): boolean {
  return id < 0
}

function parseEnv(value: unknown): RunConfiguration["env"] {
  if (!Array.isArray(value)) return []
  const out: RunConfiguration["env"] = []
  for (const item of value) {
    if (!item || typeof item !== "object") continue
    const { key, value: val } = item as Record<string, unknown>
    if (typeof key === "string" && typeof val === "string") {
      out.push({ key, value: val })
    }
  }
  return out
}

function parseBeforeLaunch(value: unknown): RunConfiguration["beforeLaunch"] {
  if (!Array.isArray(value)) return []
  const out: RunConfiguration["beforeLaunch"] = []
  for (const item of value) {
    if (!item || typeof item !== "object") continue
    const { kind, configId } = item as Record<string, unknown>
    if (kind === "run_configuration" && Number.isSafeInteger(configId)) {
      out.push({ kind: "run_configuration", configId: configId as number })
    }
  }
  return out
}

function parseCompound(value: unknown): RunConfiguration["compound"] {
  if (!value || typeof value !== "object") {
    return { configs: [], parallel: true }
  }
  const { configs, parallel } = value as Record<string, unknown>
  const list = Array.isArray(configs)
    ? configs.filter((id): id is number => Number.isSafeInteger(id))
    : []
  return { configs: list, parallel: parallel !== false }
}

function parseStoredEntry(value: unknown): StoredGlobalRunConfig | null {
  if (!value || typeof value !== "object") return null
  const raw = value as Record<string, unknown>
  const id = raw.id
  if (!Number.isSafeInteger(id) || !isGlobalRunConfigId(id as number))
    return null
  if (typeof raw.name !== "string" || typeof raw.command !== "string") {
    return null
  }
  const kind =
    raw.kind === "npm" || raw.kind === "compound" ? raw.kind : "shell"
  const now = new Date().toISOString()
  return {
    id: id as number,
    name: raw.name,
    command: raw.command,
    runLocal: raw.runLocal === true || raw.run_local === true,
    kind,
    args: typeof raw.args === "string" ? raw.args : "",
    workingDir: typeof raw.workingDir === "string" ? raw.workingDir : "",
    env: parseEnv(raw.env),
    allowParallel: raw.allowParallel === true,
    openToolWindow: raw.openToolWindow !== false,
    packageManager:
      typeof raw.packageManager === "string" ? raw.packageManager : null,
    packageJson: typeof raw.packageJson === "string" ? raw.packageJson : null,
    beforeLaunch: parseBeforeLaunch(raw.beforeLaunch),
    compound: parseCompound(raw.compound),
    temporary: raw.temporary === true,
    createdAt: typeof raw.createdAt === "string" ? raw.createdAt : now,
    updatedAt: typeof raw.updatedAt === "string" ? raw.updatedAt : now,
  }
}

function readStored(): StoredGlobalRunConfigs {
  if (typeof window === "undefined") return emptyStore()
  try {
    const raw = window.localStorage.getItem(RUN_CONFIG_GLOBAL_STORAGE_KEY)
    if (!raw) return emptyStore()
    const value: unknown = JSON.parse(raw)
    if (!value || typeof value !== "object") return emptyStore()
    const record = value as Record<string, unknown>
    const list = Array.isArray(record.commands) ? record.commands : []
    const seen = new Set<number>()
    const commands: StoredGlobalRunConfig[] = []
    for (const item of list) {
      const parsed = parseStoredEntry(item)
      if (!parsed || seen.has(parsed.id)) continue
      seen.add(parsed.id)
      commands.push(parsed)
    }
    const lastId =
      Number.isSafeInteger(record.lastId) &&
      (record.lastId as number) >= 0 &&
      !seen.has(-(record.lastId as number))
        ? (record.lastId as number)
        : commands.reduce((max, c) => Math.max(max, -c.id), 0)
    return { lastId, commands }
  } catch {
    return emptyStore()
  }
}

function writeStored(store: StoredGlobalRunConfigs): void {
  if (typeof window === "undefined") return
  try {
    window.localStorage.setItem(
      RUN_CONFIG_GLOBAL_STORAGE_KEY,
      JSON.stringify(store)
    )
    window.dispatchEvent(
      new StorageEvent("storage", { key: RUN_CONFIG_GLOBAL_STORAGE_KEY })
    )
  } catch {
    /* ignore quota/private mode */
  }
}

function toRunConfiguration(
  entry: StoredGlobalRunConfig,
  index: number
): RunConfiguration {
  return {
    ...entry,
    folderId: 0,
    sortOrder: index,
  }
}

/** Legacy global commands (`codeg:global-commands:v1`), read once and copied
 *  into the new store. The old key is never modified. */
function importLegacyGlobalCommands(): StoredGlobalRunConfig[] {
  if (typeof window === "undefined") return []
  try {
    if (window.localStorage.getItem(RUN_CONFIG_GLOBAL_IMPORTED_KEY) === "1") {
      return []
    }
    const raw = window.localStorage.getItem(RUN_CONFIG_LEGACY_GLOBAL_KEY)
    window.localStorage.setItem(RUN_CONFIG_GLOBAL_IMPORTED_KEY, "1")
    if (!raw) return []
    const value: unknown = JSON.parse(raw)
    const record = Array.isArray(value)
      ? { commands: value }
      : value && typeof value === "object"
        ? (value as Record<string, unknown>)
        : null
    if (!record || !Array.isArray(record.commands)) return []
    const now = new Date().toISOString()
    const imported: StoredGlobalRunConfig[] = []
    for (const item of record.commands) {
      if (!item || typeof item !== "object") continue
      const { id, name, command, run_local } = item as Record<string, unknown>
      if (
        !Number.isSafeInteger(id) ||
        !isGlobalRunConfigId(id as number) ||
        typeof name !== "string" ||
        typeof command !== "string"
      ) {
        continue
      }
      imported.push({
        id: id as number,
        name,
        command,
        runLocal: run_local === true,
        kind: "shell",
        args: "",
        workingDir: "",
        env: [],
        allowParallel: false,
        openToolWindow: true,
        packageManager: null,
        packageJson: null,
        beforeLaunch: [],
        compound: { configs: [], parallel: true },
        temporary: false,
        createdAt: now,
        updatedAt: now,
      })
    }
    return imported
  } catch {
    return []
  }
}

function loadWithLegacyImport(): StoredGlobalRunConfigs {
  const store = readStored()
  const imported = importLegacyGlobalCommands()
  if (imported.length === 0) return store
  const seen = new Set(store.commands.map((c) => c.id))
  const merged = [...store.commands]
  let lastId = store.lastId
  for (const entry of imported) {
    if (seen.has(entry.id)) continue
    seen.add(entry.id)
    merged.push(entry)
    lastId = Math.max(lastId, -entry.id)
  }
  const next = { lastId, commands: merged }
  writeStored(next)
  return next
}

export function listGlobalRunConfigs(): RunConfiguration[] {
  const store = loadWithLegacyImport()
  return store.commands.map(toRunConfiguration)
}

export function saveGlobalRunConfig(
  entry: Omit<StoredGlobalRunConfig, "id" | "createdAt" | "updatedAt"> & {
    id?: number | null
  }
): RunConfiguration {
  const store = readStored()
  const now = new Date().toISOString()
  if (entry.id != null && isGlobalRunConfigId(entry.id)) {
    const index = store.commands.findIndex((c) => c.id === entry.id)
    if (index >= 0) {
      const existing = store.commands[index]
      const updated: StoredGlobalRunConfig = {
        ...existing,
        ...entry,
        id: existing.id,
        createdAt: existing.createdAt,
        updatedAt: now,
      }
      store.commands[index] = updated
      writeStored(store)
      return toRunConfiguration(updated, index)
    }
  }
  const id = -(store.lastId + 1)
  const created: StoredGlobalRunConfig = {
    ...entry,
    id,
    createdAt: now,
    updatedAt: now,
  }
  store.commands.push(created)
  store.lastId += 1
  writeStored(store)
  return toRunConfiguration(created, store.commands.length - 1)
}

export function deleteGlobalRunConfig(id: number): void {
  const store = readStored()
  const next = store.commands.filter((c) => c.id !== id)
  if (next.length === store.commands.length) return
  writeStored({ ...store, commands: next })
}

export function reorderGlobalRunConfigs(ids: number[]): void {
  const store = readStored()
  const order = new Map(ids.map((id, index) => [id, index]))
  const sorted = [...store.commands].sort((a, b) => {
    const ai = order.get(a.id)
    const bi = order.get(b.id)
    if (ai == null && bi == null) return 0
    if (ai == null) return 1
    if (bi == null) return -1
    return ai - bi
  })
  writeStored({ ...store, commands: sorted })
}

export function getSelectedRunConfigId(folderId: number): number | null {
  if (typeof window === "undefined") return null
  try {
    const raw =
      window.localStorage.getItem(`${RUN_CONFIG_SELECTED_PREFIX}${folderId}`) ??
      window.localStorage.getItem(
        `${RUN_CONFIG_LEGACY_SELECTED_PREFIX}${folderId}`
      )
    if (!raw) return null
    const value = Number(raw)
    return Number.isSafeInteger(value) ? value : null
  } catch {
    return null
  }
}

export function setSelectedRunConfigId(folderId: number, id: number): void {
  if (typeof window === "undefined") return
  try {
    window.localStorage.setItem(
      `${RUN_CONFIG_SELECTED_PREFIX}${folderId}`,
      String(id)
    )
  } catch {
    /* ignore */
  }
}
