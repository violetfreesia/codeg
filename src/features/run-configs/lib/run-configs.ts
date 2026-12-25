import type {
  RunConfigBeforeLaunch,
  RunConfigCompound,
  RunConfigDraft,
  RunConfigEnvVar,
  RunConfigKind,
  RunConfiguration,
} from "../types"

export interface MacroContext {
  projectDir: string
  projectName: string
}

export const VALID_PACKAGE_MANAGERS = [
  "auto",
  "pnpm",
  "npm",
  "yarn",
  "bun",
] as const

export function emptyRunConfigDraft(): RunConfigDraft {
  return {
    id: null,
    global: false,
    name: "",
    command: "",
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
  }
}

export function draftFromConfig(config: RunConfiguration): RunConfigDraft {
  return {
    id: config.id,
    global: config.id < 0,
    name: config.name,
    command: config.command,
    runLocal: config.runLocal,
    kind: config.kind,
    args: config.args,
    workingDir: config.workingDir,
    env: config.env.map((row) => ({ ...row })),
    allowParallel: config.allowParallel,
    openToolWindow: config.openToolWindow,
    packageManager: config.packageManager,
    packageJson: config.packageJson,
    beforeLaunch: config.beforeLaunch.map((item) => ({ ...item })),
    compound: {
      configs: [...config.compound.configs],
      parallel: config.compound.parallel,
    },
    temporary: config.temporary,
  }
}

export function projectNameFromDir(projectDir: string): string {
  const trimmed = projectDir.replace(/[\\/]+$/, "")
  const parts = trimmed.split(/[\\/]/).filter(Boolean)
  return parts[parts.length - 1] ?? trimmed
}

/** Expand `$PROJECT_DIR$` / `$PROJECT_NAME$`, with `$$` escaping a literal `$`. */
export function expandMacros(text: string, ctx: MacroContext): string {
  if (!text) return ""
  const sentinel = "\u0000"
  const escaped = text.replace(/\$\$/g, sentinel)
  const expanded = escaped
    .replace(/\$PROJECT_DIR\$/g, ctx.projectDir)
    .replace(/\$PROJECT_NAME\$/g, ctx.projectName)
  return expanded.replace(new RegExp(sentinel, "g"), "$")
}

export function resolveWorkingDir(
  workingDir: string,
  projectDir: string,
  ctx?: MacroContext
): string {
  const raw = workingDir.trim()
  if (!raw) return projectDir
  const macros = ctx ?? {
    projectDir,
    projectName: projectNameFromDir(projectDir),
  }
  const expanded = expandMacros(raw, macros).trim()
  if (!expanded) return projectDir
  if (expanded.startsWith("/") || /^[A-Za-z]:[\\/]/.test(expanded)) {
    return expanded
  }
  if (expanded.startsWith("~")) return expanded
  const base = projectDir.replace(/[\\/]+$/, "")
  return `${base}/${expanded.replace(/^\.\//, "")}`
}

export function isEnvKeyValid(key: string): boolean {
  return /^[A-Za-z_][A-Za-z0-9_]*$/.test(key)
}

export type EnvRowError = "required" | "invalid" | "duplicate"

export function validateEnvRows(
  env: RunConfigEnvVar[]
): Record<number, EnvRowError> {
  const errors: Record<number, EnvRowError> = {}
  const seen = new Set<string>()
  env.forEach((row, index) => {
    const key = row.key.trim()
    if (!key) {
      if (row.value.trim()) errors[index] = "required"
      return
    }
    if (!isEnvKeyValid(key)) {
      errors[index] = "invalid"
      return
    }
    if (seen.has(key)) {
      errors[index] = "duplicate"
      return
    }
    seen.add(key)
  })
  return errors
}

export function resolveEnv(
  env: RunConfigEnvVar[],
  ctx: MacroContext
): Record<string, string> {
  const out: Record<string, string> = {}
  for (const row of env) {
    const key = row.key.trim()
    if (!key || !isEnvKeyValid(key)) continue
    out[key] = expandMacros(row.value, ctx)
  }
  return out
}

function unquote(value: string): string {
  const trimmed = value.trim()
  if (trimmed.length >= 2) {
    const first = trimmed[0]
    const last = trimmed[trimmed.length - 1]
    if ((first === '"' || first === "'") && first === last) {
      const inner = trimmed.slice(1, -1)
      if (first === '"') {
        return inner
          .replace(/\\n/g, "\n")
          .replace(/\\r/g, "\r")
          .replace(/\\t/g, "\t")
          .replace(/\\"/g, '"')
          .replace(/\\\\/g, "\\")
      }
      return inner
    }
  }
  return trimmed
}

/** Parse a `.env` file into rows. Comments, blank lines, `export ` and
 *  single/double quoted values are supported. */
export function parseDotEnv(text: string): RunConfigEnvVar[] {
  const rows: RunConfigEnvVar[] = []
  for (const rawLine of text.split(/\r?\n/)) {
    let line = rawLine.trim()
    if (!line || line.startsWith("#")) continue
    if (line.startsWith("export ")) line = line.slice(7).trim()
    const eq = line.indexOf("=")
    if (eq <= 0) continue
    const key = line.slice(0, eq).trim()
    if (!key) continue
    let rawValue = line.slice(eq + 1)
    const quoted =
      rawValue.trim().startsWith('"') || rawValue.trim().startsWith("'")
    if (!quoted) {
      const comment = rawValue.indexOf(" #")
      if (comment >= 0) rawValue = rawValue.slice(0, comment)
    }
    rows.push({ key, value: unquote(rawValue) })
  }
  return rows
}

export function resolvePackageManager(
  packageManager: string | null,
  detected?: string | null
): string {
  const chosen = (packageManager ?? "").trim()
  if (chosen && chosen !== "auto") return chosen
  const fallback = (detected ?? "").trim()
  if (fallback) return fallback
  return "npm"
}

export function resolveCommand(
  cfg: Pick<RunConfiguration, "kind" | "command" | "args" | "packageManager">,
  detected?: string | null
): string {
  const args = cfg.args.trim()
  if (cfg.kind === "compound") return ""
  if (cfg.kind === "npm") {
    const script = cfg.command.trim()
    if (!script) return ""
    const pm = resolvePackageManager(cfg.packageManager, detected)
    return `${pm} run ${script}${args ? ` -- ${args}` : ""}`
  }
  const base = cfg.command.trim()
  if (!base) return ""
  return args ? `${base} ${args}` : base
}

export interface CommandPreview {
  command: string
  cwd: string
  envCount: number
}

export function buildCommandPreview(
  cfg: Pick<
    RunConfiguration,
    "kind" | "command" | "args" | "workingDir" | "env" | "packageManager"
  >,
  ctx: MacroContext,
  detected?: string | null
): CommandPreview {
  const resolved = resolveCommand(cfg, detected)
  return {
    command: expandMacros(resolved, ctx),
    cwd: resolveWorkingDir(cfg.workingDir, ctx.projectDir, ctx),
    envCount: cfg.env.filter(
      (row) => row.key.trim() && isEnvKeyValid(row.key.trim())
    ).length,
  }
}

export function configKindOfDraft(draft: RunConfigDraft): RunConfigKind {
  return draft.kind
}

export function beforeLaunchIds(items: RunConfigBeforeLaunch[]): number[] {
  return items.map((item) => item.configId)
}

export function compoundConfig(config: RunConfiguration): RunConfigCompound {
  return config.compound
}

export function temporaryConfigName(command: string): string {
  const trimmed = command.trim().replace(/\s+/g, " ")
  if (!trimmed) return "命令"
  return trimmed.length > 24 ? `${trimmed.slice(0, 24)}…` : trimmed
}
