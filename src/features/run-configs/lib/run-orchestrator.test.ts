import { describe, expect, it } from "vitest"
import { planBeforeLaunch, planCompound } from "./run-orchestrator"
import type { RunConfiguration } from "../types"

function config(
  id: number,
  name: string,
  patch: Partial<RunConfiguration> = {}
): RunConfiguration {
  return {
    id,
    folderId: 1,
    name,
    command: name,
    sortOrder: id,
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
    createdAt: "",
    updatedAt: "",
    ...patch,
  }
}

describe("run orchestrator planning", () => {
  it("orders nested before-launch tasks and skips cycles", () => {
    const build = config(2, "build")
    const lint = config(3, "lint", {
      beforeLaunch: [{ kind: "run_configuration", configId: 2 }],
    })
    const dev = config(1, "dev", {
      beforeLaunch: [
        { kind: "run_configuration", configId: 3 },
        { kind: "run_configuration", configId: 99 },
        { kind: "run_configuration", configId: 1 },
      ],
    })
    const all = [dev, build, lint]
    expect(planBeforeLaunch(dev, all).map((c) => c.id)).toEqual([2, 3])
  })

  it("plans compound members and ignores missing/compound targets", () => {
    const a = config(2, "a")
    const b = config(3, "b")
    const nested = config(4, "nested", {
      kind: "compound",
      compound: { configs: [2], parallel: true },
    })
    const compound = config(1, "all", {
      kind: "compound",
      compound: { configs: [2, 99, 2, 4, 3], parallel: false },
    })
    const plan = planCompound(compound, [compound, a, b, nested])
    expect(plan.items.map((c) => c.id)).toEqual([2, 3])
    expect(plan.parallel).toBe(false)
  })
})
