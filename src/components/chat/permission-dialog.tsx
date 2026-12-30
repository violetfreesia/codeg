"use client"

import { useCallback, useEffect, useMemo, useRef } from "react"
import { useTranslations } from "next-intl"
import {
  ArrowRightLeft,
  FilePlus,
  FileText,
  FolderOpen,
  Globe,
  ListChecks,
  Search,
  ShieldAlert,
  ShieldOff,
  ShieldQuestion,
  Trash2,
} from "lucide-react"
import { Button } from "@/components/ui/button"
import { Badge } from "@/components/ui/badge"
import { useOverlayHostHidden } from "@/components/ui/overlay-host-hidden"
import { CodeBlock } from "@/components/ai-elements/code-block"
import { UnifiedDiffPreview } from "@/components/diff/unified-diff-preview"
import { MessageResponse } from "@/components/ai-elements/message"
import {
  BlockingCardCollapseButton,
  isPromiseLike,
  useBlockingCardCollapse,
  useBlockingCardResponse,
  type BlockingCardResponseState,
} from "@/components/chat/blocking-card-collapse"
import type {
  AgentRequest,
  Item,
  ItemId,
  RequestAnswer,
} from "@/lib/agent-contract"
import { PermissionAnswerRefusedError } from "@/lib/extensions/acp-compat"
import {
  approvalView,
  declineAnswer,
  hasRejectOption,
  optionAnswer,
  toolPreview,
  vocabularyOptions,
  type ApprovalRequest,
  type ApprovalView,
  type ToolPreview,
} from "@/lib/permission-request"
import { useAgentVocabulary } from "@/hooks/use-agent-vocabulary"
import type { AgentType } from "@/lib/types"
import { cn } from "@/lib/utils"
import { selectTranscriptItem } from "@/stores/conversation-runtime/selectors"
import { useConversationRuntimeStore } from "@/stores/conversation-runtime/store"

/** How a card hands its answer to the host: a promise keeps the card's
 *  buttons disabled until it settles (and for good once it resolves — the
 *  card goes when the request is resolved or withdrawn); a rejection shows
 *  inline with the buttons usable again, save a
 *  `PermissionAnswerRefusedError`, which the host has already told the person
 *  about. */
export type RequestResponder = (
  answer: RequestAnswer
) => void | Promise<unknown>

export interface RequestAnswerState {
  state: BlockingCardResponseState
  /** An answer is out, or went through: every control is disabled. */
  sending: boolean
  send: (answer: RequestAnswer) => void
}

/**
 * Answering one request from a card. Never optimistic: a resolved answer
 * leaves the card disabled until the store drops the request on
 * `request.resolved` / `request.withdrawn` — the same for an
 * `already_resolved` or `gone` outcome, which raises no error: someone else
 * answered, or the request went away, and the card just goes.
 */
export function useRequestAnswer(
  requestId: string | null,
  onRespond: RequestResponder
): RequestAnswerState {
  const response = useBlockingCardResponse(requestId)
  const { record } = response
  // Synchronous guard against a double click before `sending` re-renders.
  const inFlight = useRef<string | null>(null)
  const sending = response.state === "sending"
  const send = useCallback(
    (answer: RequestAnswer) => {
      if (!requestId || sending || inFlight.current === requestId) return
      const result = onRespond(answer)
      if (!isPromiseLike(result)) return
      inFlight.current = requestId
      record(requestId, "sending")
      // A refusal (an extension still deciding) was already explained in a
      // toast by the host, and the request is still open: the controls come
      // back without a second, vaguer error under them.
      result.then(undefined, (e: unknown) => {
        if (inFlight.current === requestId) inFlight.current = null
        record(
          requestId,
          e instanceof PermissionAnswerRefusedError ? "idle" : "failed"
        )
      })
    },
    [onRespond, record, requestId, sending]
  )
  return { state: response.state, sending, send }
}

/**
 * What is under an approval card's header. Some hosts clip what doesn't fit,
 * so it never takes more than this much of the page, and the options scroll
 * within their part of it: however long a label is, each of them can be
 * reached. What they are about gives way first.
 */
export const APPROVAL_BODY = "flex max-h-[60dvh] flex-col"
/** The padding, taken back by the margin, is room for a button's focus ring. */
export const APPROVAL_OPTIONS =
  "-m-1 flex max-h-[min(40dvh,20rem)] shrink-0 flex-wrap gap-2 overflow-y-auto p-1"

/** What a card shows of an approval: the agent's own words, in the user's
 *  language where the vocabulary knows them. */
export function useApprovalView(
  request: ApprovalRequest,
  agentType: AgentType | null | undefined
): ApprovalView {
  const vocabulary = useAgentVocabulary(agentType)
  return useMemo(() => {
    const view = approvalView(request)
    const labels = vocabulary.permissionOptions(vocabularyOptions(view.options))
    return {
      ...view,
      title: vocabulary.permissionTitle(view.title),
      options: view.options.map((option, index) => ({
        ...option,
        label: labels[index].name,
      })),
    }
  }, [request, vocabulary])
}

/** The transcript item a request is about, read live from the store. */
export function useRequestItem(
  conversationId: number | null | undefined,
  itemId: ItemId | undefined
): Item | null {
  return useConversationRuntimeStore((state) =>
    conversationId != null && itemId
      ? selectTranscriptItem(state, conversationId, itemId)
      : null
  )
}

interface PermissionDialogProps {
  /** An approval (any subject but `plan`, which has its own card) or an
   *  `unknown` request; `null` renders nothing. */
  request: AgentRequest | null
  /** The conversation it is open in — where the tool call an approval is
   *  about is read for the command, diff or arguments it shows. */
  conversationId?: number | null
  /** The tool call it is about, for a host that holds the call itself rather
   *  than a conversation to read it from (an assistant's mirror card). */
  item?: Item | null
  onRespond: RequestResponder
  /** Approvals waiting behind this one (only one shows at a time). */
  queued?: number
  /** Which agent asked, for saying its options in the user's language; without
   *  it they keep the words they came with. */
  agentType?: AgentType | null
}

export function PermissionDialog({
  request,
  conversationId,
  item: givenItem,
  onRespond,
  queued = 0,
  agentType,
}: PermissionDialogProps) {
  const requestId = request?.request_id ?? null
  const answer = useRequestAnswer(requestId, onRespond)
  const collapse = useBlockingCardCollapse(requestId, {
    locked: answer.sending,
  })
  const storedItem = useRequestItem(conversationId, request?.item_id)
  const item = givenItem ?? storedItem
  if (!request) return null
  if (request.type !== "approval") {
    return <UnknownRequestCard answer={answer} queued={queued} />
  }
  return (
    <ApprovalCard
      request={request}
      item={item}
      answer={answer}
      collapse={collapse}
      queued={queued}
      agentType={agentType}
    />
  )
}

function QueuedBadge({ queued }: { queued: number }) {
  const t = useTranslations("Folder.chat.permissionDialog")
  // Only one card shows at a time, so without this the remaining approvals
  // look like the agent has stopped responding.
  if (queued <= 0) return null
  return (
    <Badge variant="secondary" className="text-3xs tabular-nums">
      {t("queuedCount", { count: queued })}
    </Badge>
  )
}

function RespondFailed({ state }: { state: BlockingCardResponseState }) {
  const t = useTranslations("Folder.chat.permissionDialog")
  if (state !== "failed") return null
  return (
    <p role="alert" className="mt-2 text-xs text-destructive">
      {t("respondFailed")}
    </p>
  )
}

/** A request this build can't show: what it is isn't known, so all it offers
 *  is the decline every card has. */
function UnknownRequestCard({
  answer,
  queued,
}: {
  answer: RequestAnswerState
  queued: number
}) {
  const t = useTranslations("AgentRequests")
  return (
    <div
      role="group"
      aria-label={t("unknown.title")}
      data-decor-part="notice"
      className="mx-4 mb-3 rounded-xl border border-border/70 bg-card/95 p-3 shadow-sm"
    >
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0 space-y-1">
          <div className="flex items-center gap-1.5 text-sm font-medium">
            <ShieldQuestion className="h-4 w-4 shrink-0 text-amber-500" />
            <span className="truncate">{t("unknown.title")}</span>
          </div>
          <p className="text-xs text-muted-foreground">
            {t("unknown.description")}
          </p>
        </div>
        <QueuedBadge queued={queued} />
      </div>
      <div className="mt-3 flex flex-wrap gap-2">
        <Button
          variant="outline"
          disabled={answer.sending}
          onClick={() => answer.send(declineAnswer())}
        >
          {t("decline")}
        </Button>
      </div>
      <RespondFailed state={answer.state} />
    </div>
  )
}

/** Whether `target` is a text-entry control where plain letter / digit
 *  shortcuts must yield to typing. */
function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  if (target.isContentEditable) return true
  const tag = target.tagName
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true
  return target.closest('[contenteditable="true"], [role="textbox"]') !== null
}

function isMacPlatform(): boolean {
  if (typeof navigator === "undefined") return false
  return /Mac|iPhone|iPad|iPod/i.test(
    navigator.platform || navigator.userAgent || ""
  )
}

/** Tactile keycap hint embedded inside an approval button (`aria-hidden` so
 *  accessible button names remain exact and uncluttered). */
function Keycap({
  children,
  emphasized = false,
}: {
  children: React.ReactNode
  emphasized?: boolean
}) {
  return (
    <kbd
      aria-hidden="true"
      className={cn(
        "hidden sm:inline-flex items-center justify-center rounded px-1.5 py-0.5 font-mono text-[10px] leading-none font-medium tracking-tight",
        emphasized
          ? "bg-primary-foreground/18 text-primary-foreground/90"
          : "border border-border/70 bg-muted/70 text-muted-foreground"
      )}
    >
      {children}
    </kbd>
  )
}

function ApprovalCard({
  request,
  item,
  answer,
  collapse,
  queued,
  agentType,
}: {
  request: ApprovalRequest
  item: Item | null
  answer: RequestAnswerState
  collapse: ReturnType<typeof useBlockingCardCollapse>
  queued: number
  agentType?: AgentType | null
}) {
  const t = useTranslations("Folder.chat.permissionDialog")
  const tRequests = useTranslations("AgentRequests")
  const hidden = useOverlayHostHidden()
  const cardRef = useRef<HTMLDivElement | null>(null)
  const view = useApprovalView(request, agentType)
  const preview = useMemo(
    () => (view.subject === "tool" ? toolPreview(item) : null),
    [item, view.subject]
  )
  const offerDecline = !hasRejectOption(view)
  const isTool = view.subject === "tool"
  const isHighRisk = Boolean(
    preview?.bypassSandbox ||
      preview?.fileOps.some((op) => op.op === "delete")
  )
  const hasStructuredBody = Boolean(
    view.detail ||
      view.path ||
      view.entries.length > 0 ||
      (preview &&
        (preview.command ||
          preview.diff ||
          preview.fileOps.length > 0 ||
          preview.paths.length > 0 ||
          preview.url ||
          preview.query ||
          preview.inputFields.length > 0 ||
          preview.json))
  )

  // Avoid repeating the raw command string in both the header and the terminal
  // strip when a concise `toolSummary` is available.
  const headerTitle =
    preview?.summary &&
    preview.command &&
    view.title.trim() === preview.command.trim()
      ? preview.summary
      : view.title

  const actions = useMemo(() => {
    const list: {
      key: string
      label: string
      description?: string
      emphasized: boolean
      isReject: boolean
      answer: RequestAnswer
    }[] = view.options.map((option) => ({
      key: option.optionId,
      label: option.label,
      description: option.description ?? undefined,
      emphasized: option.emphasized,
      isReject: option.action === "reject",
      answer: optionAnswer(option.optionId),
    }))
    if (offerDecline) {
      list.push({
        key: "__decline__",
        label: tRequests("decline"),
        emphasized: false,
        isReject: true,
        answer: declineAnswer(),
      })
    }
    return list
  }, [offerDecline, tRequests, view.options])

  const primaryAllowIndex = useMemo(() => {
    const idx = actions.findIndex((a) => !a.isReject)
    return idx >= 0 ? idx : actions.length > 0 ? 0 : -1
  }, [actions])

  const primaryRejectIndex = useMemo(() => {
    for (let i = actions.length - 1; i >= 0; i -= 1) {
      if (actions[i].isReject) return i
    }
    return -1
  }, [actions])

  const modEnterLabel = useMemo(
    () => (isMacPlatform() ? "⌘↵" : "Ctrl↵"),
    []
  )

  // Keyboard shortcuts while the card is active, expanded, and idle:
  // - Cmd/Ctrl+Enter: allow primary action (works even inside composer input)
  // - Escape: reject / decline
  // - Outside text inputs: 1-9 picks the matching action, Y allows, N rejects
  useEffect(() => {
    if (hidden || collapse.collapsed || answer.sending || actions.length === 0) {
      return
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing) return
      const el = cardRef.current
      if (el?.closest("[hidden], [inert]")) return

      if (
        (e.metaKey || e.ctrlKey) &&
        !e.altKey &&
        !e.shiftKey &&
        e.key === "Enter" &&
        primaryAllowIndex >= 0
      ) {
        e.preventDefault()
        answer.send(actions[primaryAllowIndex].answer)
        return
      }

      if (
        !e.metaKey &&
        !e.ctrlKey &&
        !e.altKey &&
        !e.shiftKey &&
        e.key === "Escape" &&
        primaryRejectIndex >= 0
      ) {
        e.preventDefault()
        answer.send(actions[primaryRejectIndex].answer)
        return
      }

      if (e.metaKey || e.ctrlKey || e.altKey || isEditableTarget(e.target)) {
        return
      }

      if (/^[1-9]$/.test(e.key)) {
        const index = Number(e.key) - 1
        if (index < actions.length) {
          e.preventDefault()
          answer.send(actions[index].answer)
        }
        return
      }

      const lower = e.key.toLowerCase()
      if (lower === "y" && primaryAllowIndex >= 0) {
        e.preventDefault()
        answer.send(actions[primaryAllowIndex].answer)
      } else if (lower === "n" && primaryRejectIndex >= 0) {
        e.preventDefault()
        answer.send(actions[primaryRejectIndex].answer)
      }
    }

    window.addEventListener("keydown", onKeyDown)
    return () => window.removeEventListener("keydown", onKeyDown)
  }, [
    actions,
    answer,
    collapse.collapsed,
    hidden,
    primaryAllowIndex,
    primaryRejectIndex,
  ])

  const multiChoice = actions.length > 2
  const ShieldIcon = isHighRisk ? ShieldOff : ShieldAlert

  return (
    <div
      ref={cardRef}
      role="group"
      aria-label={headerTitle}
      data-decor-part="notice"
      data-risk={isHighRisk ? "high" : "normal"}
      className={cn(
        "relative mx-4 mb-3 overflow-hidden rounded-xl border py-2.5 ps-4 pe-3 shadow-sm before:absolute before:inset-y-0 before:start-0 before:w-[3px]",
        isHighRisk
          ? "border-destructive/40 bg-gradient-to-r from-destructive/[0.06] via-card/95 to-card/95 before:bg-destructive"
          : "border-amber-500/30 bg-gradient-to-r from-amber-500/[0.05] via-card/95 to-card/95 before:bg-amber-500"
      )}
    >
      <div
        className={
          collapse.collapsed
            ? "flex items-center justify-between gap-2"
            : "flex items-start justify-between gap-2"
        }
      >
        <div className="min-w-0 space-y-0.5">
          <div className="flex items-center gap-2 text-[13px] leading-snug font-medium text-foreground">
            <ShieldIcon
              className={cn(
                "size-4 shrink-0",
                isHighRisk ? "text-destructive" : "text-amber-500"
              )}
            />
            <span className="truncate">{headerTitle}</span>
          </div>
          {!collapse.collapsed && isTool && !hasStructuredBody && (
            <p className="ps-6 text-xs text-muted-foreground">
              {t("subtitle")}
            </p>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <QueuedBadge queued={queued} />
          {preview?.bypassSandbox && (
            <Badge
              variant="outline"
              className="border-destructive/40 bg-destructive/10 px-1.5 py-0 text-3xs font-medium text-destructive"
            >
              {t("bypassSandbox")}
            </Badge>
          )}
          {preview && (
            <Badge
              variant="outline"
              className="border-border/70 bg-muted/40 px-1.5 py-0 font-mono text-3xs text-muted-foreground"
            >
              {preview.canonical === "other"
                ? preview.name || t("kindFallbackTool")
                : preview.canonical.replace(/_/g, " ")}
            </Badge>
          )}
          <BlockingCardCollapseButton collapse={collapse} />
        </div>
      </div>

      {/* Folded, the body and the options are hidden, not unmounted: the
          scroll position and an opened <details> are still there on opening.
          No option is offered on the folded line — a one-line strip is too
          easy to hit by accident. */}
      <div
        id={collapse.bodyId}
        hidden={collapse.collapsed}
        className={APPROVAL_BODY}
      >
        {hasStructuredBody && (
          <div className="mt-2.5 max-h-[min(36vh,18rem)] space-y-2 overflow-y-auto pr-0.5">
            {view.detail && (
              <div className="rounded-lg border border-border/50 bg-muted/25 px-2.5 py-2 text-xs text-foreground/90">
                <MessageResponse>{view.detail}</MessageResponse>
              </div>
            )}

            {view.path && (
              <div className="flex items-center gap-2 rounded-lg border border-border/50 bg-muted/25 px-2.5 py-2 text-xs">
                <FolderOpen className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                <span
                  className="break-all font-mono text-foreground/90"
                  dir="ltr"
                >
                  {view.path}
                </span>
              </div>
            )}

            {view.entries.length > 0 && (
              <ul className="space-y-1 rounded-lg border border-border/50 bg-muted/25 px-2.5 py-2">
                {view.entries.map((entry, index) => (
                  <li
                    key={`${entry}-${index}`}
                    className="flex items-start gap-2 text-xs"
                  >
                    <ListChecks className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                    <span
                      className="break-all font-mono text-foreground/90"
                      dir="ltr"
                    >
                      {entry}
                    </span>
                  </li>
                ))}
              </ul>
            )}

            {preview && <ToolPreviewBody preview={preview} />}
          </div>
        )}

        <div className={cn(APPROVAL_OPTIONS, "mt-2.5 items-center")}>
          {actions.map((action, index) => {
            const shortcut =
              index === primaryAllowIndex
                ? multiChoice
                  ? `${index + 1} · ${modEnterLabel}`
                  : modEnterLabel
                : index === primaryRejectIndex
                  ? "Esc"
                  : index < 9
                    ? String(index + 1)
                    : null
            return (
              <Button
                key={action.key}
                variant={action.emphasized ? "default" : "outline"}
                size="sm"
                className={cn(
                  "h-auto min-h-8 max-w-full gap-1.5 rounded-lg px-3 py-1.5 text-xs font-medium text-start wrap-anywhere whitespace-pre-wrap",
                  action.isReject &&
                    "hover:border-destructive/50 hover:bg-destructive/5 hover:text-destructive"
                )}
                title={action.description}
                disabled={answer.sending}
                onClick={() => answer.send(action.answer)}
              >
                <span>{action.label}</span>
                {shortcut && (
                  <Keycap emphasized={action.emphasized}>{shortcut}</Keycap>
                )}
              </Button>
            )
          })}
        </div>
        <RespondFailed state={answer.state} />
      </div>
    </div>
  )
}

/** The tool call the approval is about: its command, its diff, the page or
 *  search it reaches — else its arguments one by one. */
function ToolPreviewBody({ preview }: { preview: ToolPreview }) {
  const tRequests = useTranslations("AgentRequests")
  return (
    <>
      {preview.command && (
        <div className="overflow-hidden rounded-lg border border-border/60 bg-muted/35">
          {preview.cwd && (
            <div className="flex items-center gap-1.5 border-b border-border/40 px-2.5 py-1 text-[11px] text-muted-foreground">
              <FolderOpen className="size-3 shrink-0 opacity-75" />
              <span className="truncate font-mono" dir="ltr">
                {preview.cwd}
              </span>
            </div>
          )}
          <div className="p-1.5">
            <CodeBlock code={preview.command} language="bash" />
          </div>
        </div>
      )}

      {preview.diff && <UnifiedDiffPreview diffText={preview.diff} />}

      {/* What it changes with no diff to show — a delete or a move most of
          all — named with its operation, beside the diff of the rest. */}
      {preview.fileOps.length > 0 && (
        <ul
          className="space-y-1 rounded-md border border-border/60 bg-muted/20 p-2"
          data-file-ops
        >
          {preview.fileOps.map((change) => (
            <li
              key={`${change.op}:${change.path}`}
              className="flex items-start gap-2 text-xs"
              data-file-op={change.op}
            >
              {change.op === "delete" ? (
                <Trash2 className="mt-0.5 h-3.5 w-3.5 shrink-0 text-destructive" />
              ) : change.op === "move" ? (
                <ArrowRightLeft className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted-foreground" />
              ) : change.op === "add" ? (
                <FilePlus className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted-foreground" />
              ) : (
                <FileText className="mt-0.5 h-3.5 w-3.5 shrink-0 text-muted-foreground" />
              )}
              <span className="min-w-0 space-y-0.5">
                <span
                  className={
                    change.op === "delete"
                      ? "block font-medium text-destructive"
                      : "block font-medium text-foreground/90"
                  }
                >
                  {change.op === "move" && change.fromPath
                    ? tRequests("fileOp.moveFrom", { from: change.fromPath })
                    : tRequests(`fileOp.${change.op}`)}
                </span>
                <span
                  className="block break-all font-mono text-foreground/90"
                  dir="ltr"
                >
                  {change.path}
                </span>
              </span>
            </li>
          ))}
        </ul>
      )}

      {preview.paths.length > 0 && (
        <div className="space-y-1 rounded-md border border-border/60 bg-muted/20 p-2">
          {preview.paths.map((path) => (
            <div key={path} className="flex items-center gap-2 text-xs">
              <FileText className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
              <span
                className="break-all font-mono text-foreground/90"
                dir="ltr"
              >
                {path}
              </span>
            </div>
          ))}
        </div>
      )}

      {(preview.url || preview.query) && (
        <div className="space-y-1.5 rounded-md border border-border/60 bg-muted/20 p-2">
          {preview.url && (
            <div className="flex items-center gap-2 text-xs">
              <Globe className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
              <span className="break-all font-mono text-foreground/90">
                {preview.url}
              </span>
            </div>
          )}
          {preview.query && (
            <div className="flex items-center gap-2 text-xs">
              <Search className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
              <span className="break-all text-foreground/90">
                {preview.query}
              </span>
            </div>
          )}
        </div>
      )}

      {/* Nothing above applies (an MCP tool's call, say): its parameters one
          by one, a long text with its line breaks — not the whole call as
          escaped JSON, which stays one click away below. */}
      {preview.inputFields.length > 0 && (
        <div className="space-y-1.5 rounded-md border border-border/60 bg-muted/20 p-2 text-xs">
          <dl className="space-y-1.5">
            {preview.inputFields.map((field) => (
              <div
                key={JSON.stringify(field.path)}
                className={
                  field.multiline ? "space-y-0.5" : "flex items-start gap-2"
                }
              >
                <dt
                  className="shrink-0 font-mono text-muted-foreground"
                  dir="ltr"
                >
                  {field.path.map((name, index) => (
                    <span key={index}>
                      {index > 0 && (
                        <span aria-hidden className="px-0.5 opacity-60">
                          ›
                        </span>
                      )}
                      {name}
                    </span>
                  ))}
                </dt>
                <dd
                  className={
                    field.multiline
                      ? "whitespace-pre-wrap break-words rounded bg-muted/40 p-1.5 text-foreground/90"
                      : "min-w-0 whitespace-pre-wrap break-words text-foreground/90"
                  }
                >
                  {field.value}
                </dd>
              </div>
            ))}
          </dl>
          {preview.json && (
            <details>
              <summary className="cursor-pointer text-muted-foreground">
                JSON
              </summary>
              <pre className="mt-1 whitespace-pre-wrap break-all text-foreground/90">
                {preview.json}
              </pre>
            </details>
          )}
        </div>
      )}

      {preview.inputFields.length === 0 && preview.json && (
        <pre className="rounded-md border border-border/60 bg-muted/20 p-2 text-xs whitespace-pre-wrap break-all text-foreground/90">
          {preview.json}
        </pre>
      )}
    </>
  )
}
