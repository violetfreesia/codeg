"use client"

import { useActiveFolder } from "@/contexts/active-folder-context"
import { useOptionalWorkbenchRoute } from "@/contexts/workbench-route-context"
import { useZoomLevel } from "@/hooks/use-appearance"
import { useIsMobile } from "@/hooks/use-mobile"
import { RUN_CONFIGS_ENABLED } from "../config"

/** Width of the run widget cluster at 100% zoom. */
export const RUN_WIDGET_WIDTH = 248

export function useRunWidgetWidth(): number {
  const { activeFolder } = useActiveFolder()
  const route = useOptionalWorkbenchRoute()
  const isMobile = useIsMobile()
  const { zoomLevel } = useZoomLevel()
  if (
    !RUN_CONFIGS_ENABLED ||
    isMobile ||
    !activeFolder ||
    route?.isConversations !== true
  ) {
    return 0
  }
  return Math.round((RUN_WIDGET_WIDTH * zoomLevel) / 100)
}
