import { getShellTransport, getTransport } from "@/lib/transport"
import type {
  RunConfigInput,
  RunConfigPackageScripts,
  RunConfiguration,
} from "./types"

export async function listRunConfigs(
  folderId: number
): Promise<RunConfiguration[]> {
  return getTransport().call("run_configs_list", { folderId })
}

export async function createRunConfig(
  folderId: number,
  input: RunConfigInput
): Promise<RunConfiguration> {
  return getTransport().call("run_configs_create", { folderId, input })
}

export async function updateRunConfig(
  id: number,
  input: RunConfigInput
): Promise<RunConfiguration> {
  return getTransport().call("run_configs_update", { id, input })
}

export async function deleteRunConfig(id: number): Promise<void> {
  return getTransport().call("run_configs_delete", { id })
}

export async function reorderRunConfigs(
  folderId: number,
  ids: number[]
): Promise<void> {
  return getTransport().call("run_configs_reorder", { folderId, ids })
}

export async function getRunConfigPackageScripts(
  folderId: number,
  packageJson?: string | null
): Promise<RunConfigPackageScripts> {
  return getTransport().call("run_configs_package_scripts", {
    folderId,
    packageJson: packageJson ?? null,
  })
}

export async function runConfigRunLocal(params: {
  command: string
  folderPath: string
  remoteHost: string | null
  workingDir: string | null
  env?: Record<string, string>
}): Promise<void> {
  return getShellTransport().call("run_config_run_local", {
    command: params.command,
    folderPath: params.folderPath,
    remoteHost: params.remoteHost,
    workingDir: params.workingDir,
    env: params.env ?? null,
  })
}
