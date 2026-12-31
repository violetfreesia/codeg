"use client"

import { Send } from "lucide-react"
import { useTranslations } from "next-intl"

import { SettingsSection } from "@/components/shared/settings-section"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import {
  isPromptingSendBehavior,
  PROMPTING_SEND_BEHAVIORS,
  savePromptingSendBehavior,
  usePromptingSendBehavior,
  type PromptingSendBehavior,
} from "@/lib/prompting-send-behavior"

const BEHAVIOR_LABEL_KEYS: Record<PromptingSendBehavior, "queue" | "steer"> = {
  queue: "queue",
  steer: "steer",
}

export function PromptingSendBehaviorSettingsSection() {
  const t = useTranslations("PromptingSendBehaviorSettings")
  const behavior = usePromptingSendBehavior()

  return (
    <SettingsSection
      icon={Send}
      title={t("title")}
      description={t("description")}
      htmlFor="prompting-send-behavior"
      control={
        <Select
          value={behavior}
          onValueChange={(next) => {
            if (!isPromptingSendBehavior(next)) return
            savePromptingSendBehavior(next)
          }}
        >
          <SelectTrigger
            id="prompting-send-behavior"
            size="sm"
            className="w-52 bg-background text-xs"
          >
            <SelectValue />
          </SelectTrigger>
          <SelectContent align="end">
            {PROMPTING_SEND_BEHAVIORS.map((id) => (
              <SelectItem key={id} value={id}>
                {t(BEHAVIOR_LABEL_KEYS[id])}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      }
    />
  )
}
