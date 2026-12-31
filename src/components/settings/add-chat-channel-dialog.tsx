"use client"

import { useCallback, useId, useState } from "react"
import { Loader2 } from "lucide-react"
import { useTranslations } from "next-intl"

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
import { createChatChannel, saveChatChannelToken } from "@/lib/api"
import type { ChannelType } from "@/lib/types"
import { toErrorMessage } from "@/lib/app-error"

interface AddChatChannelDialogProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  onChannelAdded: () => void
}

export function AddChatChannelDialog({
  open,
  onOpenChange,
  onChannelAdded,
}: AddChatChannelDialogProps) {
  const t = useTranslations("ChatChannelSettings")
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const [name, setName] = useState("")
  const [channelType, setChannelType] = useState<ChannelType>("telegram")
  const [token, setToken] = useState("")
  const [chatId, setChatId] = useState("")
  const [appId, setAppId] = useState("")
  const [baseUrl, setBaseUrl] = useState("https://ilinkai.weixin.qq.com")
  const [topicMode, setTopicMode] = useState(false)
  const [qqTargetType, setQqTargetType] = useState<"c2c" | "group">("c2c")
  const [qqTargetOpenid, setQqTargetOpenid] = useState("")
  const [qqAllowedOpenids, setQqAllowedOpenids] = useState("")
  const [qqMarkdownSupport, setQqMarkdownSupport] = useState(false)
  const [dailyReportEnabled, setDailyReportEnabled] = useState(false)
  const [dailyReportTime, setDailyReportTime] = useState("18:00")
  const topicModeId = useId()
  const qqMarkdownId = useId()

  const resetForm = useCallback(() => {
    setName("")
    setChannelType("telegram")
    setToken("")
    setChatId("")
    setAppId("")
    setBaseUrl("https://ilinkai.weixin.qq.com")
    setTopicMode(false)
    setQqTargetType("c2c")
    setQqTargetOpenid("")
    setQqAllowedOpenids("")
    setQqMarkdownSupport(false)
    setDailyReportEnabled(false)
    setDailyReportTime("18:00")
    setError(null)
  }, [])

  const handleOpenChange = useCallback(
    (nextOpen: boolean) => {
      if (!nextOpen) resetForm()
      onOpenChange(nextOpen)
    },
    [onOpenChange, resetForm]
  )

  const handleSubmit = useCallback(async () => {
    if (!name.trim()) {
      setError(t("nameRequired"))
      return
    }
    if (
      (channelType === "qq" || channelType === "lark") &&
      !appId.trim()
    ) {
      setError(t("appIdRequired"))
      return
    }
    if (channelType !== "weixin" && !token.trim()) {
      setError(t("tokenRequired"))
      return
    }
    if (channelType !== "weixin" && channelType !== "qq" && !chatId.trim()) {
      setError(t("chatIdRequired"))
      return
    }

    setLoading(true)
    setError(null)
    try {
      const allowedOpenids = qqAllowedOpenids
        .split(/[\s,，]+/)
        .map((s) => s.trim())
        .filter(Boolean)

      const configJson =
        channelType === "weixin"
          ? JSON.stringify({ base_url: baseUrl })
          : channelType === "lark"
            ? JSON.stringify({ app_id: appId, chat_id: chatId })
            : channelType === "qq"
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

      const channel = await createChatChannel({
        name: name.trim(),
        channelType,
        configJson,
        enabled: true,
        dailyReportEnabled,
        dailyReportTime: dailyReportEnabled ? dailyReportTime : null,
      })

      if (channelType !== "weixin" && token.trim()) {
        await saveChatChannelToken(channel.id, token.trim())
      }

      handleOpenChange(false)
      onChannelAdded()
    } catch (err) {
      const msg = toErrorMessage(err)
      setError(msg)
    } finally {
      setLoading(false)
    }
  }, [
    name,
    token,
    chatId,
    channelType,
    appId,
    baseUrl,
    topicMode,
    qqTargetType,
    qqTargetOpenid,
    qqAllowedOpenids,
    qqMarkdownSupport,
    dailyReportEnabled,
    dailyReportTime,
    handleOpenChange,
    onChannelAdded,
    t,
  ])

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("addChannel")}</DialogTitle>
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

          <div className="space-y-1.5">
            <label className="text-xs font-medium">{t("channelType")}</label>
            <Select
              value={channelType}
              onValueChange={(v) => {
                setChannelType(v as ChannelType)
                setError(null)
              }}
            >
              <SelectTrigger>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="telegram">Telegram</SelectItem>
                <SelectItem value="lark">{t("lark")}</SelectItem>
                <SelectItem value="weixin">{t("weixin")}</SelectItem>
                <SelectItem value="qq">{t("qq")}</SelectItem>
              </SelectContent>
            </Select>
          </div>

          {(channelType === "lark" || channelType === "qq") && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium">App ID</label>
              <Input
                value={appId}
                onChange={(e) => setAppId(e.target.value)}
                placeholder={channelType === "qq" ? "102xxxxxx" : "cli_xxxxx"}
              />
            </div>
          )}

          {channelType !== "weixin" && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium">
                {channelType === "telegram" ? "Bot Token" : "App Secret"}
              </label>
              <Input
                type="password"
                value={token}
                onChange={(e) => setToken(e.target.value)}
                placeholder={
                  channelType === "telegram" ? "123456:ABC-DEF..." : "xxxxx"
                }
              />
            </div>
          )}

          {channelType !== "weixin" && channelType !== "qq" && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium">Chat ID</label>
              <Input
                value={chatId}
                onChange={(e) => setChatId(e.target.value)}
                placeholder={
                  channelType === "telegram" ? "-100123456789" : "oc_xxxxx"
                }
              />
            </div>
          )}

          {channelType === "qq" && (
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

          {channelType === "telegram" && (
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

          {channelType === "weixin" && (
            <p className="text-xs text-muted-foreground">
              {t("weixinScanDescription")}
            </p>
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
            onClick={() => handleOpenChange(false)}
            disabled={loading}
          >
            {t("cancel")}
          </Button>
          <Button onClick={handleSubmit} disabled={loading}>
            {loading && <Loader2 className="h-3.5 w-3.5 animate-spin mr-1" />}
            {t("create")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
