import type { RunConfiguration } from "../types"

export function findConfigById(
  configs: RunConfiguration[],
  id: number
): RunConfiguration | undefined {
  return configs.find((config) => config.id === id)
}

/**
 * Resolve a configuration's Before-launch tasks, in order, skipping missing
 * references and cycles. Depth is bounded so a malformed graph can never hang
 * the runner.
 */
export function planBeforeLaunch(
  config: RunConfiguration,
  all: RunConfiguration[]
): RunConfiguration[] {
  const result: RunConfiguration[] = []
  const visited = new Set<number>([config.id])
  const walk = (current: RunConfiguration, depth: number) => {
    if (depth > 8) return
    for (const task of current.beforeLaunch) {
      if (task.kind !== "run_configuration") continue
      if (visited.has(task.configId)) continue
      const target = findConfigById(all, task.configId)
      if (!target || target.kind === "compound") continue
      visited.add(target.id)
      walk(target, depth + 1)
      result.push(target)
    }
  }
  walk(config, 0)
  return result
}

export function planCompound(
  config: RunConfiguration,
  all: RunConfiguration[]
): { items: RunConfiguration[]; parallel: boolean } {
  const seen = new Set<number>([config.id])
  const items: RunConfiguration[] = []
  for (const id of config.compound.configs) {
    if (seen.has(id)) continue
    const target = findConfigById(all, id)
    if (!target || target.kind === "compound") continue
    seen.add(id)
    items.push(target)
  }
  return { items, parallel: config.compound.parallel }
}
