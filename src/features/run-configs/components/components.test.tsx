import { fireEvent, render, screen } from "@testing-library/react"
import { beforeEach, describe, expect, it, vi } from "vitest"
import { useState } from "react"
import { EnvEditor } from "./env-editor"
import { CommandPreview } from "./command-preview"
import type { RunConfigEnvVar } from "../types"

vi.mock("next-intl", () => ({ useLocale: () => "en" }))

function EnvHarness() {
  const [env, setEnv] = useState<RunConfigEnvVar[]>([
    { key: "API_URL", value: "http://localhost" },
  ])
  return <EnvEditor env={env} onChange={setEnv} />
}

describe("run config components", () => {
  beforeEach(() => {
    localStorage.clear()
  })

  it("adds env rows and imports a .env blob", () => {
    render(<EnvHarness />)
    expect(screen.getByDisplayValue("API_URL")).toBeInTheDocument()
    fireEvent.click(screen.getByText("Add variable"))
    expect(screen.getAllByPlaceholderText("API_URL").length).toBe(2)
    fireEvent.click(screen.getByText("Import .env"))
    fireEvent.change(screen.getByPlaceholderText("Paste .env content here"), {
      target: { value: "NEW_VAR=1\nAPI_URL=http://new" },
    })
    fireEvent.click(screen.getByText("Import"))
    expect(screen.getByDisplayValue("http://new")).toBeInTheDocument()
    expect(screen.getByDisplayValue("NEW_VAR")).toBeInTheDocument()
  })

  it("shows the resolved npm command preview", () => {
    render(
      <CommandPreview
        config={{
          kind: "npm",
          command: "dev",
          args: "--port 3000",
          workingDir: "$PROJECT_DIR$/web",
          env: [{ key: "A", value: "1" }],
          packageManager: "pnpm",
          compound: { configs: [], parallel: true },
        }}
        folderPath="/repo"
        detectedPackageManager="pnpm"
      />
    )
    expect(screen.getByText("pnpm run dev -- --port 3000")).toBeInTheDocument()
    expect(screen.getByText("cwd: /repo/web")).toBeInTheDocument()
    expect(screen.getByText("1 env")).toBeInTheDocument()
  })
})
