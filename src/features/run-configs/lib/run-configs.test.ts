import { describe, expect, it } from "vitest"
import {
  buildCommandPreview,
  expandMacros,
  parseDotEnv,
  resolveCommand,
  resolveEnv,
  resolvePackageManager,
  resolveWorkingDir,
  temporaryConfigName,
  validateEnvRows,
} from "./run-configs"

describe("run-configs pure helpers", () => {
  const ctx = { projectDir: "/repo", projectName: "repo" }

  it("expands macros and escapes $$", () => {
    expect(expandMacros("$PROJECT_DIR$/web", ctx)).toBe("/repo/web")
    expect(expandMacros("$PROJECT_NAME$:$$HOME", ctx)).toBe("repo:$HOME")
    expect(expandMacros("plain", ctx)).toBe("plain")
  })

  it("resolves working directories relative to the project root", () => {
    expect(resolveWorkingDir("", "/repo")).toBe("/repo")
    expect(resolveWorkingDir("$PROJECT_DIR$/web", "/repo")).toBe("/repo/web")
    expect(resolveWorkingDir("apps/web", "/repo")).toBe("/repo/apps/web")
    expect(resolveWorkingDir("/abs/path", "/repo")).toBe("/abs/path")
    expect(resolveWorkingDir("~/x", "/repo")).toBe("~/x")
  })

  it("validates env rows", () => {
    expect(
      validateEnvRows([
        { key: "API_URL", value: "x" },
        { key: "", value: "" },
        { key: "1BAD", value: "x" },
        { key: "API_URL", value: "y" },
        { key: "", value: "orphan" },
      ])
    ).toEqual({ 2: "invalid", 3: "duplicate", 4: "required" })
  })

  it("resolves env values with macros", () => {
    expect(
      resolveEnv(
        [
          { key: "ROOT", value: "$PROJECT_DIR$/x" },
          { key: "BAD KEY", value: "ignored" },
        ],
        ctx
      )
    ).toEqual({ ROOT: "/repo/x" })
  })

  it("parses .env files", () => {
    const rows = parseDotEnv(
      [
        "# comment",
        "export API_URL=http://localhost:8080",
        'QUOTED="line\\nnext"',
        "SINGLE='value # not comment'",
        "PLAIN=value # inline comment",
        "",
      ].join("\n")
    )
    expect(rows).toEqual([
      { key: "API_URL", value: "http://localhost:8080" },
      { key: "QUOTED", value: "line\nnext" },
      { key: "SINGLE", value: "value # not comment" },
      { key: "PLAIN", value: "value" },
    ])
  })

  it("builds npm and shell commands", () => {
    expect(
      resolveCommand(
        {
          kind: "shell",
          command: "pnpm dev",
          args: "--port 3000",
          packageManager: null,
        },
        null
      )
    ).toBe("pnpm dev --port 3000")
    expect(
      resolveCommand(
        {
          kind: "npm",
          command: "dev",
          args: "--port 3000",
          packageManager: "pnpm",
        },
        null
      )
    ).toBe("pnpm run dev -- --port 3000")
    expect(
      resolveCommand(
        { kind: "npm", command: "dev", args: "", packageManager: null },
        "yarn"
      )
    ).toBe("yarn run dev")
    expect(
      resolveCommand({
        kind: "compound",
        command: "",
        args: "",
        packageManager: null,
      })
    ).toBe("")
  })

  it("resolves package managers", () => {
    expect(resolvePackageManager("bun", "pnpm")).toBe("bun")
    expect(resolvePackageManager("auto", "yarn")).toBe("yarn")
    expect(resolvePackageManager(null, null)).toBe("npm")
  })

  it("builds command previews", () => {
    const preview = buildCommandPreview(
      {
        kind: "npm",
        command: "dev",
        args: "--port 3000",
        workingDir: "$PROJECT_DIR$/web",
        env: [
          { key: "A", value: "1" },
          { key: "", value: "" },
        ],
        packageManager: "pnpm",
      },
      ctx
    )
    expect(preview).toEqual({
      command: "pnpm run dev -- --port 3000",
      cwd: "/repo/web",
      envCount: 1,
    })
  })

  it("names temporary configs from the command", () => {
    expect(temporaryConfigName("echo hello")).toBe("echo hello")
    expect(temporaryConfigName("  ")).toBe("命令")
    expect(temporaryConfigName("a".repeat(40)).length).toBeLessThanOrEqual(25)
  })
})
