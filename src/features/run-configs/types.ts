export type RunConfigKind = "shell" | "npm" | "compound"

export interface RunConfigEnvVar {
  key: string
  value: string
}

export interface RunConfigBeforeLaunch {
  kind: "run_configuration"
  configId: number
}

export interface RunConfigCompound {
  configs: number[]
  parallel: boolean
}

export interface RunConfiguration {
  id: number
  folderId: number
  name: string
  command: string
  sortOrder: number
  runLocal: boolean
  kind: RunConfigKind
  args: string
  workingDir: string
  env: RunConfigEnvVar[]
  allowParallel: boolean
  openToolWindow: boolean
  packageManager: string | null
  packageJson: string | null
  beforeLaunch: RunConfigBeforeLaunch[]
  compound: RunConfigCompound
  temporary: boolean
  createdAt: string
  updatedAt: string
}

export interface RunConfigDraft {
  id: number | null
  global: boolean
  name: string
  command: string
  runLocal: boolean
  kind: RunConfigKind
  args: string
  workingDir: string
  env: RunConfigEnvVar[]
  allowParallel: boolean
  openToolWindow: boolean
  packageManager: string | null
  packageJson: string | null
  beforeLaunch: RunConfigBeforeLaunch[]
  compound: RunConfigCompound
  temporary: boolean
}

export interface RunConfigInput {
  name?: string
  command?: string
  runLocal?: boolean
  sortOrder?: number
  kind?: RunConfigKind
  args?: string
  workingDir?: string
  env?: RunConfigEnvVar[]
  allowParallel?: boolean
  openToolWindow?: boolean
  packageManager?: string | null
  packageJson?: string | null
  beforeLaunch?: RunConfigBeforeLaunch[]
  compound?: RunConfigCompound
  temporary?: boolean
}

export interface RunConfigPackageScript {
  name: string
  command: string
}

export interface RunConfigPackageScripts {
  packageManager: string
  scripts: RunConfigPackageScript[]
}
