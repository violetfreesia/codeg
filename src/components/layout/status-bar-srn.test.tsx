import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { NextIntlClientProvider } from "next-intl"
import { describe, expect, it, vi } from "vitest"

import enMessages from "@/i18n/messages/en.json"

// The status bar's leading entry is the quick actions alone: no SRN status
// and no sign-in row in its panel, and the account is not read for this
// corner. The account's own menu (the phone UI's card) is covered by
// `status-bar-srn.web.test.tsx` and the mobile settings tests; the quick
// actions' rows are `quick-actions-menu.test.tsx`'s, so here they are one
// marked item.
const accountReads = vi.hoisted(() =>
  vi.fn(async () => ({ status: "signedOut" }))
)
vi.mock("@/lib/srn-account/source", () => ({
  getSrnAccountSource: () => ({
    kind: "desktop",
    read: accountReads,
    onChange: async () => () => {},
  }),
}))
vi.mock("@/components/layout/quick-actions-menu", async () => {
  const { DropdownMenuItem } = await import("@/components/ui/dropdown-menu")
  return {
    useQuickActions: () => ({}),
    QuickActionsItems: () => (
      <DropdownMenuItem data-quick-actions="">QUICK-ACTIONS</DropdownMenuItem>
    ),
    QuickActionsDialogs: () => null,
  }
})

import { StatusBarSrn } from "./status-bar-srn"

function mount() {
  return render(
    <NextIntlClientProvider locale="en" messages={enMessages}>
      <StatusBarSrn />
    </NextIntlClientProvider>
  )
}

describe("StatusBarSrn — the quick actions alone", () => {
  it("the trigger is the quick actions, with no account status on it", () => {
    mount()
    const trigger = screen.getByRole("button", { name: "Quick actions" })
    expect(trigger).toHaveAttribute("aria-haspopup", "menu")
    expect(document.querySelector("[data-srn-status]")).toBeNull()
    expect(document.querySelector("[data-srn-avatar]")).toBeNull()
    expect(accountReads).not.toHaveBeenCalled()
  })

  it("the panel holds the quick actions and nothing of SRN or sign-in", async () => {
    mount()
    await userEvent.click(screen.getByRole("button", { name: "Quick actions" }))
    const menu = screen.getByRole("menu")
    expect([...menu.children].map((el) => el.textContent)).toEqual([
      "QUICK-ACTIONS",
    ])
    expect(menu).not.toHaveTextContent(/SRN|Sign in|Sign out|Not signed in/)
    expect(accountReads).not.toHaveBeenCalled()
  })
})

describe("SRN wording", () => {
  it("says SRN, not SpaceRing, in every language", async () => {
    const locales = [
      "en",
      "zh-CN",
      "zh-TW",
      "ja",
      "ko",
      "es",
      "de",
      "fr",
      "pt",
      "ar",
    ]
    const strings = (node: unknown): string[] =>
      typeof node === "string"
        ? [node]
        : Object.values(node as Record<string, unknown>).flatMap(strings)
    for (const locale of locales) {
      const { default: messages } = await import(
        `@/i18n/messages/${locale}.json`
      )
      for (const namespace of ["SrnAccount", "Harness"]) {
        const said = strings(messages[namespace])
        expect(said.length, `${locale} ${namespace}`).toBeGreaterThan(0)
        expect(
          said.filter((text) => text.includes("SpaceRing")),
          `${locale} ${namespace}`
        ).toEqual([])
      }
      expect(messages.SrnAccount.errors.network, locale).toContain("SRN")
      expect(messages.SrnAccount.actions.goingToSrn, locale).toContain("SRN")
      expect(messages.SrnAccount.actions.openConsole, locale).toContain("SRN")
    }
    expect(enMessages.SrnAccount.errors.revoked).toBe(
      "SRN ended this sign-in. Sign in again."
    )
    expect(enMessages.Harness.errors.network).toBe(
      "SRN Harness could not be reached. Check the connection and try again."
    )
  })

  it("every problem the account names has words, never its key", async () => {
    const { SRN_PROBLEMS } = await import("@/lib/srn-account/problems")
    const errors = enMessages.SrnAccount.errors as Record<string, string>
    for (const name of SRN_PROBLEMS) {
      expect(errors[name], name).toBeTruthy()
    }
  })
})
