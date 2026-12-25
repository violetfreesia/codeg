import { fireEvent, render, screen } from "@testing-library/react"
import { beforeEach, describe, expect, it, vi } from "vitest"
import type { RunConfiguration } from "../types"
import { RunWidget } from "./run-widget"

const h = vi.hoisted(() => ({
  configs: [] as RunConfiguration[],
  running: false,
  run: vi.fn(async () => {}),
  stop: vi.fn(async () => {}),
  rerun: vi.fn(async () => {}),
  save: vi.fn(async () => ({}) as RunConfiguration),
}))

vi.mock("next-intl", () => ({ useLocale: () => "en" }))
vi.mock("@/contexts/active-folder-context", () => ({
  useActiveFolder: () => ({
    activeFolder: { id: 1, name: "codeg", path: "/repo" },
    activeFolderId: 1,
  }),
}))
vi.mock("@/contexts/workbench-route-context", () => ({
  useOptionalWorkbenchRoute: () => ({
    routeId: "conversations",
    isConversations: true,
    setRoute: () => {},
    openConversations: () => {},
  }),
}))
vi.mock("../hooks/use-run-configs", () => ({
  useRunConfigs: () => ({
    configs: h.configs,
    activeConfig: h.configs[0] ?? null,
    loading: false,
    refresh: vi.fn(),
    select: vi.fn(),
    save: h.save,
    remove: vi.fn(),
    reorder: vi.fn(),
    packageScripts: null,
    loadPackageScripts: vi.fn(),
  }),
}))
vi.mock("../hooks/use-run-sessions", () => ({
  useRunSessions: () => ({
    sessions: [],
    exitCodes: {},
    runningConfigIds: new Set(
      h.running && h.configs[0] ? [h.configs[0].id] : []
    ),
    run: h.run,
    stop: h.stop,
    rerun: h.rerun,
    stopCompound: vi.fn(async () => {}),
  }),
}))
vi.mock("../hooks/use-run-shortcuts", () => ({ useRunShortcuts: () => {} }))
vi.mock("./run-config-dialog", () => ({
  RunConfigDialog: ({ open }: { open: boolean }) =>
    open ? <div data-testid="dialog-open" /> : null,
}))
vi.mock("./quick-run-dialog", () => ({ QuickRunDialog: () => null }))
vi.mock("./package-scripts-menu", () => ({ PackageScriptsDialog: () => null }))

function config(): RunConfiguration {
  return {
    id: 5,
    folderId: 1,
    name: "dev",
    command: "pnpm dev",
    sortOrder: 0,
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
  }
}

describe("RunWidget", () => {
  beforeEach(() => {
    h.configs = [config()]
    h.running = false
    h.run.mockClear()
    h.stop.mockClear()
    h.rerun.mockClear()
    h.save.mockClear()
  })

  it("shows the active configuration and runs it", () => {
    render(<RunWidget />)
    expect(screen.getByText("dev")).toBeInTheDocument()
    fireEvent.click(screen.getByRole("button", { name: "Run" }))
    expect(h.run).toHaveBeenCalledWith(h.configs[0])
  })

  it("shows rerun and stop while running", () => {
    h.running = true
    render(<RunWidget />)
    fireEvent.click(screen.getByRole("button", { name: "Stop" }))
    expect(h.stop).toHaveBeenCalledWith(5)
    fireEvent.click(screen.getByRole("button", { name: "Rerun" }))
    expect(h.rerun).toHaveBeenCalledWith(h.configs[0])
  })

  it("offers to add a configuration when there are none", () => {
    h.configs = []
    render(<RunWidget />)
    fireEvent.click(
      screen.getByRole("button", { name: "Add run configuration" })
    )
    expect(screen.getByTestId("dialog-open")).toBeInTheDocument()
  })
})
