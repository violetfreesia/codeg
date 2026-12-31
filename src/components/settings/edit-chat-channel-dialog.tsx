"use client"

import { useCallback, useEffect, useId, useState } from "react"
import { Loader2 } from "lucide-react"
import { useTranslations } from "next-intl"
import { toast } from "sonner"

import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { Switch } from "@/components/ui/switch"
import {
  updateChatChannel,
  saveChatChannelToken,
  getChatChannelHasToken,
} from "@/lib/api"
import type { ChatChannelInfo } from "@/lib/types"
import { toErrorMessage } from "@/lib/app-error"

interface EditChatChannelDialogProps {
  open: boolean
  channel: ChatChannelInfo
  onOpenChange: (open: boolean) => void
  onChannelUpdated: () => void
}

function parseChannelConfig(raw: string): Record<string, unknown> {
  try {
    const parsed: unknown = JSON.parse(raw || "{}")
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>
    }
  } catch {
    // Fallback to empty object on corrupted config_json
  }
  return {}
}

export function EditChatChannelDialog({
  open,
  channel,
  onOpenChange,
  onChannelUpdated,
}: EditChatChannelDialogProps) {
  const t = useTranslations("ChatChannelSettings")
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const initialConfig = parseChannelConfig(channel.config_json)
  const [name, setName] = useState(channel.name)
  const [token, setToken] = useState("")
  const [chatId, setChatId] = useState(
    typeof initialConfig.chat_id === "string" ? initialConfig.chat_id : ""
  )
  const [appId, setAppId] = useState(
    typeof initialConfig.app_id === "string" ? initialConfig.app_id : ""
  )
  const [baseUrl, setBaseUrl] = useState(
    typeof initialConfig.base_url === "string" ? initialConfig.base_url : ""
  )
  const [topicMode, setTopicMode] = useState(Boolean(initialConfig.topic_mode))
  const [qqTargetType, setQqTargetType] = useState<"c2c" | "group">(
    initialConfig.target_type === "group" ? "group" : "c2c"
  )
  const [qqTargetOpenid, setQqTargetOpenid] = useState(
    typeof initialConfig.target_openid === "string"
      ? initialConfig.target_openid
      : ""
  )
  const [qqAllowedOpenids, setQqAllowedOpenids] = useState(
    Array.isArray(initialConfig.allowed_openids)
      ? initialConfig.allowed_openids.join(", ")
      : ""
  )
  const [qqMarkdownSupport, setQqMarkdownSupport] = useState(
    Boolean(initialConfig.markdown_support)
  )
  const [dailyReportEnabled, setDailyReportEnabled] = useState(
    channel.daily_report_enabled
  )
  const [dailyReportTime, setDailyReportTime] = useState(
    channel.daily_report_time || "18:00"
  )
  const [hasToken, setHasToken] = useState(false)
  const topicModeId = useId()
  const qqMarkdownId = useId()

  useEffect(() => {
    if (!open) return
    const cfg = parseChannelConfig(channel.config_json)
    setName(channel.name)
    setToken("")
    setChatId(typeof cfg.chat_id === "string" ? cfg.chat_id : "")
    setAppId(typeof cfg.app_id === "string" ? cfg.app_id : "")
    setBaseUrl(typeof cfg.base_url === "string" ? cfg.base_url : "")
    setTopicMode(Boolean(cfg.topic_mode))
    setQqTargetType(cfg.target_type === "group" ? "group" : "c2c")
    setQqTargetOpenid(
      typeof cfg.target_openid === "string" ? cfg.target_openid : ""
    )
    setQqAllowedOpenids(
      Array.isArray(cfg.allowed_openids) ? cfg.allowed_openids.join(", ") : ""
    )
    setQqMarkdownSupport(Boolean(cfg.markdown_support))
    setDailyReportEnabled(channel.daily_report_enabled)
    setDailyReportTime(channel.daily_report_time || "18:00")
    setError(null)
    getChatChannelHasToken(channel.id)
      .then(setHasToken)
      .catch(() => {})
  }, [open, channel])

  const handleSubmit = useCallback(async () => {
    if (!name.trim()) {
      setError(t("nameRequired"))
      return
    }
    if (
      (channel.channel_type === "qq" || channel.channel_type === "lark") &&
      !appId.trim()
    ) {
      setError(t("appIdRequired"))
      return
    }
    if (
      channel.channel_type !== "weixin" &&
      channel.channel_type !== "qq" &&
      !chatId.trim()
    ) {
      setError(t("chatIdRequired"))
      return
    }

    setLoading(true)
    setError(null)
    try {
      const allowedOpenids = qqAllowedOpenids
        .split(/[\s,，]+/)
        .map((s: string) => s.trim())
        .filter(Boolean)

      const configJson =
        channel.channel_type === "weixin"
          ? JSON.stringify({ base_url: baseUrl })
          : channel.channel_type === "lark"
            ? JSON.stringify({ app_id: appId, chat_id: chatId })
            : channel.channel_type === "qq"
              ? JSON.stringify({
                  app_id: appId.trim(),
                  ...(qqTargetOpenid.trim()
                    ? {
                        target_type: qqTargetType,
                        target_openid: qqTargetOpenid.trim(),
                      }
                    : {}),
                  allowed_openids: allowedOpenids,
                  markdown_support: qqMarkdownSupport,
                })
              : JSON.stringify({ chat_id: chatId, topic_mode: topicMode })

      await updateChatChannel({
        id: channel.id,
        name: name.trim(),
        configJson,
        dailyReportEnabled,
        dailyReportTime: dailyReportEnabled ? dailyReportTime : null,
      })

      if (token.trim()) {
        await saveChatChannelToken(channel.id, token.trim())
      }

      onOpenChange(false)
      onChannelUpdated()
      toast.success(t("editSuccess"))
    } catch (err: unknown) {
      const msg = toErrorMessage(err)
      setError(msg)
    } finally {
      setLoading(false)
    }
  }, [
    name,
    token,
    chatId,
    channel,
    appId,
    baseUrl,
    topicMode,
    qqTargetType,
    qqTargetOpenid,
    qqAllowedOpenids,
    qqMarkdownSupport,
    dailyReportEnabled,
    dailyReportTime,
    onOpenChange,
    onChannelUpdated,
    t,
  ])

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("editChannel")}</DialogTitle>
        </DialogHeader>

        <div className="space-y-4">
          <div className="space-y-1.5">
            <label className="text-xs font-medium">{t("channelName")}</label>
            <Input
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t("channelNamePlaceholder")}
            />
          </div>

          {(channel.channel_type === "lark" ||
            channel.channel_type === "qq") && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium">App ID</label>
              <Input
                value={appId}
                onChange={(e) => setAppId(e.target.value)}
                placeholder={
                  channel.channel_type === "qq" ? "102xxxxxx" : "cli_xxxxx"
                }
              />
            </div>
          )}

          {channel.channel_type !== "weixin" && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium">
                {channel.channel_type === "telegram"
                  ? "Bot Token"
                  : "App Secret"}
              </label>
              <Input
                type="password"
                value={token}
                onChange={(e) => setToken(e.target.value)}
                placeholder={
                  hasToken ? t("tokenPlaceholderKeep") : t("tokenRequired")
                }
              />
            </div>
          )}

          {channel.channel_type !== "weixin" &&
            channel.channel_type !== "qq" && (
              <div className="space-y-1.5">
                <label className="text-xs font-medium">Chat ID</label>
                <Input
                  value={chatId}
                  onChange={(e) => setChatId(e.target.value)}
                  placeholder={
                    channel.channel_type === "telegram"
                      ? "-100123456789"
                      : "oc_xxxxx"
                  }
                />
              </div>
            )}

          {channel.channel_type === "qq" && (
            <>
              <div className="grid grid-cols-3 gap-2">
                <div className="space-y-1.5">
                  <label className="text-xs font-medium">
                    {t("qqTargetType")}
                  </label>
                  <Select
                    value={qqTargetType}
                    onValueChange={(v) =>
                      setQqTargetType(v as "c2c" | "group")
                    }
                  >
                    <SelectTrigger>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="c2c">{t("qqTargetC2c")}</SelectItem>
                      <SelectItem value="group">
                        {t("qqTargetGroup")}
                      </SelectItem>
                    </SelectContent>
                  </Select>
                </div>
                <div className="col-span-2 space-y-1.5">
                  <label className="text-xs font-medium">
                    {t("qqTargetOpenid")}
                  </label>
                  <Input
                    value={qqTargetOpenid}
                    onChange={(e) => setQqTargetOpenid(e.target.value)}
                    placeholder={t("qqTargetOpenidPlaceholder")}
                  />
                </div>
              </div>
              <p className="-mt-2 text-xs text-muted-foreground">
                {t("qqTargetOpenidHint")}
              </p>

              <div className="space-y-1.5">
                <label className="text-xs font-medium">
                  {t("qqAllowedOpenids")}
                </label>
                <Input
                  value={qqAllowedOpenids}
                  onChange={(e) => setQqAllowedOpenids(e.target.value)}
                  placeholder={t("qqAllowedOpenidsPlaceholder")}
                />
                <p className="text-xs text-muted-foreground">
                  {t("qqAllowedOpenidsHint")}
                </p>
              </div>

              <div className="rounded-md border border-border/70 p-3">
                <div className="flex items-center justify-between gap-3">
                  <div>
                    <label
                      htmlFor={qqMarkdownId}
                      className="text-xs font-medium"
                    >
                      {t("qqMarkdownSupport")}
                    </label>
                    <p className="mt-1 text-xs text-muted-foreground">
                      {t("qqMarkdownSupportHint")}
                    </p>
                  </div>
                  <Switch
                    id={qqMarkdownId}
                    checked={qqMarkdownSupport}
                    onCheckedChange={setQqMarkdownSupport}
                  />
                </div>
              </div>
            </>
          )}

          {channel.channel_type === "telegram" && (
            <div className="rounded-md border border-border/70 p-3">
              <div className="flex items-center justify-between gap-3">
                <div>
                  <label htmlFor={topicModeId} className="text-xs font-medium">
                    {t("topicMode")}
                  </label>
                  <p className="mt-1 text-xs text-muted-foreground">
                    {t("topicModeHint")}
                  </p>
                </div>
                <Switch
                  id={topicModeId}
                  checked={topicMode}
                  onCheckedChange={setTopicMode}
                />
              </div>
            </div>
          )}

          {channel.channel_type === "weixin" && baseUrl && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium">Base URL</label>
              <Input value={baseUrl} disabled />
            </div>
          )}

          <div className="flex items-center justify-between">
            <label className="text-xs font-medium">{t("dailyReport")}</label>
            <Switch
              checked={dailyReportEnabled}
              onCheckedChange={setDailyReportEnabled}
            />
          </div>

          {dailyReportEnabled && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium">
                {t("dailyReportTime")}
              </label>
              <Input
                type="time"
                value={dailyReportTime}
                onChange={(e) => setDailyReportTime(e.target.value)}
              />
            </div>
          )}

          {error && (
            <div className="rounded-md border border-red-500/30 bg-red-500/5 px-3 py-2 text-xs text-red-400">
              {error}
            </div>
          )}
        </div>

        <DialogFooter>
          <Button
            variant="outline"
            onClick={() => onOpenChange(false)}
            disabled={loading}
          >
            {t("cancel")}
          </Button>
          <Button onClick={handleSubmit} disabled={loading}>
            {loading && <Loader2 className="h-3.5 w-3.5 animate-spin mr-1" />}
            {t("save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
