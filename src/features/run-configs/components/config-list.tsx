"use client"

import { useCallback, type PointerEvent } from "react"
import { GripVertical, Layers, Package, Terminal } from "lucide-react"
import { Reorder, useDragControls } from "motion/react"
import { cn } from "@/lib/utils"
import { useRunConfigMessages } from "../lib/messages"
import type { RunConfiguration } from "../types"

interface ConfigListProps {
  configs: RunConfiguration[]
  selectedId: number | null
  onSelect: (id: number) => void
  onReorder: (ids: number[]) => void
  dragDisabled: boolean
}

export function kindIcon(kind: RunConfiguration["kind"]) {
  if (kind === "npm") return Package
  if (kind === "compound") return Layers
  return Terminal
}

interface ItemProps {
  config: RunConfiguration
  selected: boolean
  disabled: boolean
  onSelect: (id: number) => void
  children: (
    startDrag: (event: PointerEvent<HTMLButtonElement>) => void
  ) => React.ReactNode
}

function ConfigReorderItem({
  config,
  selected,
  disabled,
  onSelect,
  children,
}: ItemProps) {
  const dragControls = useDragControls()
  const startDrag = useCallback(
    (event: PointerEvent<HTMLButtonElement>) => {
      event.preventDefault()
      event.stopPropagation()
      if (!disabled) dragControls.start(event)
    },
    [disabled, dragControls]
  )
  return (
    <Reorder.Item
      as="div"
      value={config}
      drag={disabled ? false : "y"}
      dragListener={false}
      dragControls={dragControls}
      dragMomentum={false}
      layout="position"
      className={cn(
        "cursor-pointer rounded-lg border bg-card p-2 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/40",
        selected && "border-primary/60 bg-primary/5"
      )}
      tabIndex={0}
      onClick={() => onSelect(config.id)}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget) return
        if (event.key !== "Enter" && event.key !== " ") return
        event.preventDefault()
        onSelect(config.id)
      }}
    >
      {children(startDrag)}
    </Reorder.Item>
  )
}

function Group({
  configs,
  selectedId,
  onSelect,
  onReorder,
  dragDisabled,
}: {
  configs: RunConfiguration[]
  selectedId: number | null
  onSelect: (id: number) => void
  onReorder: (ids: number[]) => void
  dragDisabled: boolean
}) {
  const { m } = useRunConfigMessages()
  if (configs.length === 0) return null
  return (
    <Reorder.Group
      as="div"
      axis="y"
      values={configs}
      onReorder={(next: RunConfiguration[]) =>
        onReorder(next.map((config) => config.id))
      }
      className="space-y-1.5"
    >
      {configs.map((config) => {
        const Icon = kindIcon(config.kind)
        return (
          <ConfigReorderItem
            key={config.id}
            config={config}
            selected={selectedId === config.id}
            disabled={dragDisabled || configs.length < 2}
            onSelect={onSelect}
          >
            {(startDrag) => (
              <div className="flex items-center gap-2 overflow-hidden">
                <button
                  type="button"
                  className="cursor-grab rounded p-0.5 text-muted-foreground hover:bg-muted active:cursor-grabbing disabled:cursor-default disabled:opacity-40"
                  onPointerDown={startDrag}
                  onClick={(event) => event.stopPropagation()}
                  disabled={dragDisabled || configs.length < 2}
                  aria-label={m("dialog.title")}
                >
                  <GripVertical className="h-3.5 w-3.5" />
                </button>
                <Icon className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5">
                    <span className="truncate text-sm font-medium">
                      {config.name}
                    </span>
                    {config.temporary ? (
                      <span className="shrink-0 rounded bg-muted px-1 text-2xs text-muted-foreground">
                        {m("widget.temporary")}
                      </span>
                    ) : null}
                  </div>
                  <div className="mt-0.5 truncate font-mono text-2xs text-muted-foreground">
                    {config.kind === "compound"
                      ? `${config.compound.configs.length} configs`
                      : config.command}
                  </div>
                </div>
              </div>
            )}
          </ConfigReorderItem>
        )
      })}
    </Reorder.Group>
  )
}

export function RunConfigList({
  configs,
  selectedId,
  onSelect,
  onReorder,
  dragDisabled,
}: ConfigListProps) {
  const { m } = useRunConfigMessages()
  const folderConfigs = configs.filter((config) => config.id > 0)
  const globalConfigs = configs.filter((config) => config.id < 0)
  const handleFolderReorder = (ids: number[]) => {
    const folderSet = new Set(folderConfigs.map((c) => c.id))
    const merged = configs.map((c) => c.id)
    let cursor = 0
    const next = merged.map((id) => (folderSet.has(id) ? ids[cursor++] : id))
    onReorder(next)
  }
  const handleGlobalReorder = (ids: number[]) => {
    const globalSet = new Set(globalConfigs.map((c) => c.id))
    const merged = configs.map((c) => c.id)
    let cursor = 0
    const next = merged.map((id) => (globalSet.has(id) ? ids[cursor++] : id))
    onReorder(next)
  }
  return (
    <div className="space-y-4">
      {folderConfigs.length > 0 ? (
        <div className="space-y-1.5">
          <div className="px-1 text-2xs font-medium text-muted-foreground">
            {m("dialog.folderGroup")}
          </div>
          <Group
            configs={folderConfigs}
            selectedId={selectedId}
            onSelect={onSelect}
            onReorder={handleFolderReorder}
            dragDisabled={dragDisabled}
          />
        </div>
      ) : null}
      {globalConfigs.length > 0 ? (
        <div className="space-y-1.5">
          <div className="px-1 text-2xs font-medium text-muted-foreground">
            {m("dialog.globalGroup")}
          </div>
          <Group
            configs={globalConfigs}
            selectedId={selectedId}
            onSelect={onSelect}
            onReorder={handleGlobalReorder}
            dragDisabled={dragDisabled}
          />
        </div>
      ) : null}
    </div>
  )
}
