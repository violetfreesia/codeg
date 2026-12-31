import { describe, expect, it } from "vitest"
import {
  RUN_CONFIG_MESSAGES,
  interpolate,
  translateRunConfig,
} from "./messages"

describe("run config messages", () => {
  it("has only keys known to the English catalog", () => {
    const enKeys = new Set(Object.keys(RUN_CONFIG_MESSAGES.en))
    for (const [locale, catalog] of Object.entries(RUN_CONFIG_MESSAGES)) {
      for (const key of Object.keys(catalog)) {
        expect(enKeys.has(key), `${locale}:${key}`).toBe(true)
      }
    }
  })

  it("falls back to English and interpolates variables", () => {
    expect(translateRunConfig("unknown", "widget.run")).toBe("Run")
    expect(translateRunConfig("zh-CN", "dialog.previewEnv", { count: 2 })).toBe(
      "2 个环境变量"
    )
    expect(interpolate("a {x} b {y}", { x: 1 })).toBe("a 1 b {y}")
  })
})
