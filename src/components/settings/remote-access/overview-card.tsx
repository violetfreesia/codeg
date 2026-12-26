"use client"

// The status card at the top of the Remote access page: can anything reach
// this computer right now, through what, and how many devices are using it
// — with the button that matters most next to it ("Add device"). It shares
// the list rows' grid, so its text column lines up with theirs. The devices
// in use are not listed here; the list below has their dots. The SpaceRing
// (SR) relay is hidden in this build: only self-hosted relays count here.

import { AlertTriangle, MonitorSmartphone, QrCode } from "lucide-react"
import { useTranslations } from "next-intl"

import { Button } from "@/components/ui/button"
import type { RelayStatus } from "@/lib/remote-access/types"
import { cn } from "@/lib/utils"

import { ROW_GRID, useLooseT } from "./parts"
import { onlineRelayLinks, ownLinksOf } from "./relay-text"

type Tone = "ok" | "warn" | "off"

const ICON_TONE: Record<Tone, string> = {
  ok: "bg-emerald-500/15 text-emerald-700 dark:text-emerald-400",
  warn: "bg-amber-500/15 text-amber-700 dark:text-amber-400",
  off: "bg-muted text-muted-foreground",
}

export function StatusCard({
  directOn,
  relayStatus,
  devicesInUse,
  devicesAdded,
  onAdd,
  onUseDirect,
}: {
  /** Direct access is on (served: it carries this page). */
  directOn: boolean
  /** `undefined` while loading; `null` when it could not be read. */
  relayStatus: RelayStatus | null | undefined
  /** Devices connected right now. */
  devicesInUse: number
  /** Devices in the list below. */
  devicesAdded: number
  onAdd: () => void
  onUseDirect: () => void
}) {
  const t = useTranslations("RemoteAccessSettings.status")
  const lt = useLooseT()

  const ownOn = ownLinksOf(relayStatus).some((link) => link.enabled)
  const online = onlineRelayLinks(relayStatus).filter(
    (link) => link.kind === "own"
  )
  const anyOn = directOn || ownOn

  const addButton = (variant: "default" | "outline") => (
    <Button key="add" variant={variant} onClick={onAdd}>
      <QrCode className="size-4" aria-hidden="true" />
      {t("add")}
    </Button>
  )

  if (!anyOn) {
    return (
      <section
        aria-label={t("label")}
        className={cn(ROW_GRID, "rounded-xl border bg-card")}
      >
        <span
          className={cn(
            "grid size-9 place-items-center rounded-lg",
            ICON_TONE.off
          )}
        >
          <MonitorSmartphone className="size-[18px]" aria-hidden="true" />
        </span>
        <div className="col-span-2 flex min-w-0 flex-col gap-1">
          <h2 className="text-[13.5px] leading-5 font-semibold">
            {t("offTitle")}
          </h2>
          <p className="text-xs leading-[18px] text-muted-foreground">
            {t("offDescription")}
          </p>
          <div className="mt-2 flex flex-wrap gap-2">
            <Button variant="outline" onClick={onUseDirect}>
              {t("useDirect")}
            </Button>
          </div>
        </div>
      </section>
    )
  }

  const using =
    devicesInUse > 0
      ? t("inUse", { count: devicesInUse })
      : devicesAdded > 0
        ? t("noneInUse")
        : t("noneAdded")

  let tone: Tone = "ok"
  let title = ""
  let line = ""
  const actions: React.ReactNode[] = []
  if (online.length > 0) {
    title = t("anyNetworkTitle")
    const via = online.map((link) => link.name)
    if (directOn) via.push(lt("direct.title"))
    line = t("via", { methods: via.join(lt("listSeparator")) })
    actions.push(addButton("default"))
  } else if (directOn) {
    title = t("directOnlyTitle")
    line = t("directOnly")
    actions.push(addButton("default"))
  } else {
    // A self-hosted relay is switched on but none is online yet, and
    // direct access is off: nothing can reach this computer right now.
    tone = "warn"
    title = t("unreachableTitle")
    line = t("connecting")
    actions.push(addButton("default"))
  }

  return (
    <section
      aria-label={t("label")}
      className={cn(ROW_GRID, "rounded-xl border bg-card")}
    >
      <span
        className={cn(
          "grid size-9 place-items-center rounded-lg",
          ICON_TONE[tone]
        )}
      >
        {tone === "warn" ? (
          <AlertTriangle className="size-[18px]" aria-hidden="true" />
        ) : (
          <MonitorSmartphone className="size-[18px]" aria-hidden="true" />
        )}
      </span>
      <div className="flex min-w-0 flex-col gap-0.5">
        <h2 className="text-[13.5px] leading-5 font-semibold">{title}</h2>
        <p className="text-xs leading-[18px] text-muted-foreground">
          {line} · {using}
        </p>
      </div>
      <div className="flex flex-wrap items-center justify-end gap-2">
        {actions}
      </div>
    </section>
  )
}
