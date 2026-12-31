"use client"

/**
 * Default send behavior when the user submits a message while the agent is
 * still responding to the current turn.
 *
 * Kept in localStorage like other composer preferences (mention panel tabs,
 * keyboard shortcuts): it only shapes client-side composer submission and
 * syncs live across windows via a custom event + native `storage` event.
 */

import { useSyncExternalStore } from "react"

const PREFS_KEY = "settings:prompting-send-behavior:v1"
const PREFS_EVENT = "codeg:prompting-send-behavior-changed"

export const PROMPTING_SEND_BEHAVIORS = ["queue", "steer"] as const

export type PromptingSendBehavior = (typeof PROMPTING_SEND_BEHAVIORS)[number]

export const DEFAULT_PROMPTING_SEND_BEHAVIOR: PromptingSendBehavior = "queue"

export function isPromptingSendBehavior(
  value: unknown
): value is PromptingSendBehavior {
  return (
    typeof value === "string" &&
    (PROMPTING_SEND_BEHAVIORS as readonly string[]).includes(value)
  )
}

export function loadPromptingSendBehavior(): PromptingSendBehavior {
  if (typeof window === "undefined") {
    return DEFAULT_PROMPTING_SEND_BEHAVIOR
  }
  try {
    const raw = localStorage.getItem(PREFS_KEY)
    return isPromptingSendBehavior(raw) ? raw : DEFAULT_PROMPTING_SEND_BEHAVIOR
  } catch {
    return DEFAULT_PROMPTING_SEND_BEHAVIOR
  }
}

function notifyThisWindow(): void {
  window.dispatchEvent(new CustomEvent(PREFS_EVENT))
}

export function savePromptingSendBehavior(
  behavior: PromptingSendBehavior
): void {
  if (typeof window === "undefined") return
  try {
    localStorage.setItem(PREFS_KEY, behavior)
  } catch {
    /* ignore */
  }
  notifyThisWindow()
}

let snapshot: PromptingSendBehavior | null = null
const listeners = new Set<() => void>()
let windowBound = false

function refresh(): void {
  const next = loadPromptingSendBehavior()
  if (snapshot === next) return
  snapshot = next
  for (const listener of listeners) listener()
}

function bindWindow(): void {
  if (windowBound || typeof window === "undefined") return
  windowBound = true
  window.addEventListener(PREFS_EVENT, refresh)
  window.addEventListener("storage", (event) => {
    if (event.key !== null && event.key !== PREFS_KEY) return
    refresh()
  })
}

export function getPromptingSendBehavior(): PromptingSendBehavior {
  bindWindow()
  if (typeof window === "undefined") return DEFAULT_PROMPTING_SEND_BEHAVIOR
  snapshot ??= loadPromptingSendBehavior()
  return snapshot
}

export function subscribePromptingSendBehavior(
  onChange: () => void
): () => void {
  bindWindow()
  listeners.add(onChange)
  return () => {
    listeners.delete(onChange)
  }
}

function getServerPromptingSendBehavior(): PromptingSendBehavior {
  return DEFAULT_PROMPTING_SEND_BEHAVIOR
}

export function usePromptingSendBehavior(): PromptingSendBehavior {
  return useSyncExternalStore(
    subscribePromptingSendBehavior,
    getPromptingSendBehavior,
    getServerPromptingSendBehavior
  )
}

/** Test seam: clear cached snapshot so the next read hits storage. */
export function resetPromptingSendBehaviorCacheForTests(): void {
  snapshot = null
}
