import { beforeEach, describe, expect, it } from "vitest"
import {
  RUN_CONFIG_GLOBAL_STORAGE_KEY,
  RUN_CONFIG_LEGACY_GLOBAL_KEY,
} from "../config"
import {
  deleteGlobalRunConfig,
  getSelectedRunConfigId,
  isGlobalRunConfigId,
  listGlobalRunConfigs,
  reorderGlobalRunConfigs,
  saveGlobalRunConfig,
  setSelectedRunConfigId,
} from "./global-store"

describe("run config global store", () => {
  beforeEach(() => {
    localStorage.clear()
  })

  it("imports legacy global commands once without touching the old key", () => {
    localStorage.setItem(
      RUN_CONFIG_LEGACY_GLOBAL_KEY,
      JSON.stringify({
        lastId: 1,
        commands: [
          { id: -1, name: "open", command: "open .", run_local: true },
        ],
      })
    )
    const first = listGlobalRunConfigs()
    expect(first).toHaveLength(1)
    expect(first[0]).toMatchObject({
      id: -1,
      name: "open",
      kind: "shell",
      runLocal: true,
    })
    expect(localStorage.getItem(RUN_CONFIG_LEGACY_GLOBAL_KEY)).not.toBeNull()
    deleteGlobalRunConfig(-1)
    expect(listGlobalRunConfigs()).toHaveLength(0)
  })

  it("creates, updates, reorders and deletes global configs with negative ids", () => {
    const created = saveGlobalRunConfig({
      name: "a",
      command: "echo a",
      runLocal: false,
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
    })
    expect(isGlobalRunConfigId(created.id)).toBe(true)
    const second = saveGlobalRunConfig({
      ...created,
      id: null,
      name: "b",
      command: "echo b",
    })
    expect(second.id).not.toBe(created.id)
    expect(listGlobalRunConfigs().map((c) => c.name)).toEqual(["a", "b"])
    reorderGlobalRunConfigs([second.id, created.id])
    expect(listGlobalRunConfigs().map((c) => c.name)).toEqual(["b", "a"])
    const updated = saveGlobalRunConfig({
      ...created,
      id: created.id,
      name: "a2",
    })
    expect(updated.name).toBe("a2")
    deleteGlobalRunConfig(created.id)
    expect(listGlobalRunConfigs().map((c) => c.id)).toEqual([second.id])
  })

  it("reads the legacy selected id and writes the new key", () => {
    localStorage.setItem("lastCmd:7", "12")
    expect(getSelectedRunConfigId(7)).toBe(12)
    setSelectedRunConfigId(7, -3)
    expect(getSelectedRunConfigId(7)).toBe(-3)
    expect(localStorage.getItem(RUN_CONFIG_GLOBAL_STORAGE_KEY)).toBeNull()
  })
})
