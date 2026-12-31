"use client"

import type { ComponentType, ReactNode } from "react"
import {
  Bot,
  ListTodo,
  MessagesSquare,
  Settings,
  SquarePen,
} from "lucide-react"
import { useTranslations } from "next-intl"

import { cn } from "@/lib/utils"

import { type MobileTab } from "./mobile-location"

/** The tab roots shown in the mobile navigation chrome (assistant & tasks
 *  remain routable via deep links, without taking space in the bottom dock). */
export const MOBILE_NAV_TABS: readonly MobileTab[] = [
  "conversations",
  "settings",
]

export const MOBILE_TAB_ICONS: Record<
  MobileTab,
  ComponentType<{ className?: string }>
> = {
  conversations: MessagesSquare,
  assistant: Bot,
  tasks: ListTodo,
  // The account, the computers, the workbench's pages and every Settings
  // page.
  settings: Settings,
}

/** A tab's icon, on a 1.4375rem square. */
export const MOBILE_TAB_ICON_SIZE = "size-[1.4375rem]"

/** How far a tab root's list must keep its last row above the bar's top
 *  edge: the bar floats over the list, which scrolls on under it — and so
 *  does the connection notice over the bar, while it shows. */
export const MOBILE_TAB_BAR_INSET =
  "calc(3.875rem + max(var(--safe-bottom), 0.625rem) + 1rem + var(--connection-notice-room, 0px))"

/** The frosted glass both pieces of the bar are made of. */
const MOBILE_TAB_GLASS =
  "pointer-events-auto bg-background/60 shadow-[0_8px_26px_rgba(0,0,0,0.12)] ring-1 ring-border/80 backdrop-blur-[14px] backdrop-saturate-[1.8] dark:bg-card/60"

/**
 * The tabs along the bottom: a single floating 3-slot glass capsule with
 * Sessions, New conversation, and Settings in order. "New conversation" opens
 * a draft screen above the active tab rather than being a tab of its own, so
 * the active tab stays selected underneath.
 * `badges` puts a count (or a dot, for `true`) on a tab's icon.
 */
export function MobileTabBar({
  active,
  onSelect,
  onNew,
  badges,
  centered = false,
  iconsOnly = false,
}: {
  active: MobileTab
  onSelect: (tab: MobileTab) => void
  onNew: () => void
  badges?: Partial<Record<MobileTab, number | boolean>>
  /** Over a page as wide as the screen (a tablet's tasks): a phone's width
   *  of it, in the middle. */
  centered?: boolean
  /** At the foot of a list narrower than a phone (a tablet's list beside
   *  its screen), where the names would be cut: the icons, named for the
   *  screen reader and the pointer. */
  iconsOnly?: boolean
}) {
  const t = useTranslations("Mobile")
  const renderTab = (tab: MobileTab) => {
    const Icon = MOBILE_TAB_ICONS[tab]
    const selected = tab === active
    return (
      <li key={tab} className="min-w-0">
        <button
          type="button"
          onClick={() => onSelect(tab)}
          aria-current={selected ? "page" : undefined}
          title={iconsOnly ? t(`tabs.${tab}`) : undefined}
          className={cn(
            "flex h-full w-full flex-col items-center justify-center gap-px rounded-[calc(var(--radius)*2.7)] text-[0.65625rem] transition-transform active:scale-[0.96]",
            selected
              ? "bg-foreground/[0.08] font-semibold text-foreground"
              : "font-medium text-muted-foreground"
          )}
        >
          <span className="relative">
            <Icon className={MOBILE_TAB_ICON_SIZE} />
            <MobileTabBadge value={badges?.[tab]} />
          </span>
          <span className={iconsOnly ? "sr-only" : "max-w-full truncate px-1"}>
            {t(`tabs.${tab}`)}
          </span>
        </button>
      </li>
    )
  }
  return (
    <nav
      data-bottom-dock=""
      aria-label={t("tabBar")}
      className={cn(
        "pointer-events-none absolute inset-x-0 bottom-0 z-30 flex items-center px-3.5 select-none pb-[max(var(--safe-bottom),0.625rem)]",
        centered && "mx-auto max-w-[30rem]"
      )}
    >
      <ul
        className={cn(
          "grid h-[3.875rem] min-w-0 flex-1 grid-cols-3 rounded-[calc(var(--radius)*3.1)] p-1",
          MOBILE_TAB_GLASS
        )}
      >
        {renderTab("conversations")}
        <li className="min-w-0">
          <button
            type="button"
            onClick={onNew}
            title={iconsOnly ? t("newConversation") : undefined}
            className="flex h-full w-full flex-col items-center justify-center gap-px rounded-[calc(var(--radius)*2.7)] text-[0.65625rem] font-medium text-foreground transition-transform active:scale-[0.96]"
          >
            <span className="relative">
              <SquarePen className={MOBILE_TAB_ICON_SIZE} aria-hidden />
            </span>
            <span className={iconsOnly ? "sr-only" : "max-w-full truncate px-1"}>
              {t("newConversation")}
            </span>
          </button>
        </li>
        {renderTab("settings")}
      </ul>
    </nav>
  )
}

export function MobileTabBadge({
  value,
}: {
  value: number | boolean | undefined
}): ReactNode {
  if (value == null || value === false || value === 0) return null
  if (value === true) {
    return (
      <span
        aria-hidden
        className="absolute -end-0.5 -top-0.5 size-2 rounded-full bg-destructive ring-2 ring-background"
      />
    )
  }
  return (
    <span className="absolute -end-2.5 -top-1 min-w-4 rounded-4xl bg-destructive px-1 text-center text-[0.625rem] leading-4 font-semibold text-white ring-2 ring-background">
      {value > 99 ? "99+" : value}
    </span>
  )
}
