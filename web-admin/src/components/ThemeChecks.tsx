import { ArrowDown, ArrowUp, GripVertical } from "lucide-react"
import { Field, Segments, SwitchRow } from "@/components/common"
import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { move, toggle, type Settings } from "@/lib/diagnostics"

export function SitePicker({ sites, selected, onChange, label }: {
  sites: Settings["sites"]; selected: string[]; onChange: (keys: string[]) => void; label: string
}) {
  const all = sites.map(([id]) => id)
  const count = all.filter((key) => selected.includes(key)).length
  return (
    <Card className="gap-4 p-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="text-sm font-medium">{label} · {count} / {all.length}</h3>
        <div className="flex gap-1">
          <Button type="button" variant="ghost" size="xs" onClick={() => onChange([...selected, ...all.filter((key) => !selected.includes(key))])}>全选</Button>
          <Button type="button" variant="ghost" size="xs" onClick={() => onChange([])}>取消全选</Button>
        </div>
      </div>
      {!sites.length && <p className="text-sm text-muted-foreground">请在检测设置中选择平台</p>}
      <div className="grid gap-x-3 gap-y-2 sm:grid-cols-2">
        {sites.map(([key, name]) => (
          <label key={key} className="flex cursor-pointer items-center gap-2 py-1 text-sm">
            <input className="size-4 shrink-0 accent-primary" type="checkbox" checked={selected.includes(key)} onChange={() => onChange(toggle(selected, key))} />
            {name}
          </label>
        ))}
      </div>
    </Card>
  )
}

type Display = {
  home: string[]
  display: string
  show_region: boolean
  media: boolean
  quality: boolean
  details: string[] | null
  history: boolean
  show_dns: boolean
  show_time: boolean
}

const defaults: Display = {
  home: [], display: "prefer4", show_region: false, media: true, quality: true,
  details: null, history: true, show_dns: true, show_time: true,
}

export function ThemeChecks({ detail, saved, change, sites }: {
  detail: boolean; saved: unknown; change: (value: Display) => void; sites: Settings["sites"]
}) {
  const config = { ...defaults, ...saved as Partial<Display> }
  const patch = (values: Partial<Display>) => change({ ...config, ...values })
  if (detail) return (
    <div className="space-y-4 py-4">
      <p className="text-xs leading-relaxed text-muted-foreground">仅影响本主题。检测任务和访客权限由「网络检测 → 节点设置」控制。</p>
      <SwitchRow label="显示流媒体" checked={config.media} onChange={(media) => patch({ media })} />
      <SwitchRow label="显示 IP 质量" checked={config.quality} onChange={(quality) => patch({ quality })} />
      {(config.media || config.quality) && <>
        <SwitchRow label="显示变化历史" checked={config.history} onChange={(history) => patch({ history })} />
        <SwitchRow label="显示检测时间" checked={config.show_time} onChange={(show_time) => patch({ show_time })} />
      </>}
      {config.media && <>
        <SwitchRow label="显示 DNS 比对结果" checked={config.show_dns} onChange={(show_dns) => patch({ show_dns })} />
        <SwitchRow label="跟随已启用的平台" hint="关闭后可单独选择详情页展示的平台，未启用的平台会自动隐藏。"
          checked={config.details === null} onChange={(all) => patch({ details: all ? null : sites.map(([key]) => key) })} />
        {config.details !== null && <SitePicker label="详情展示项目" sites={sites} selected={config.details} onChange={(details) => patch({ details })} />}
      </>}
    </div>
  )
  const labels = Object.fromEntries(sites)
  const order = config.home.filter((k) => labels[k])
  const reorder = (from: number, to: number) => patch({ home: move(order, from, to) })
  return (
    <div className="space-y-4 py-4">
      <Card className="gap-4 p-5">
        <Field label="首页节点卡片" hint="仅影响本主题。访客只能看到已启用且获准公开的平台。取消全选可隐藏首页摘要。">
          <Segments label="首页协议" value={config.display} onPick={(display) => patch({ display })}
            options={[{ key: "prefer4", label: "IPv4 优先" }, { key: "both", label: "双栈分行" }, { key: "ipv4", label: "仅 IPv4" }, { key: "ipv6", label: "仅 IPv6" }]} />
        </Field>
        <SwitchRow label="显示地区" checked={config.show_region} onChange={(show_region) => patch({ show_region })} />
        {!!order.length && <div className="space-y-1 border-t pt-3">
          <p className="mb-3 text-xs text-muted-foreground">拖动或使用箭头调整展示顺序</p>
          {order.map((key, i) => (
            <div key={key} draggable onDragStart={(e) => e.dataTransfer.setData("application/x-monitor-site", key)}
              onDragOver={(e) => e.preventDefault()} onDrop={(e) => { e.preventDefault(); reorder(order.indexOf(e.dataTransfer.getData("application/x-monitor-site")), i) }}
              className="flex cursor-grab items-center gap-2 rounded-md bg-muted/60 p-2 text-sm">
              <GripVertical className="size-4 shrink-0 text-muted-foreground" />
              <span className="flex-1">{labels[key]}</span>
              <Button type="button" variant="ghost" size="xs" aria-label={"上移 " + labels[key]} disabled={!i} onClick={() => reorder(i, i - 1)}><ArrowUp /></Button>
              <Button type="button" variant="ghost" size="xs" aria-label={"下移 " + labels[key]} disabled={i === order.length - 1} onClick={() => reorder(i, i + 1)}><ArrowDown /></Button>
            </div>
          ))}
        </div>}
      </Card>
      <SitePicker label="展示项目" sites={sites} selected={config.home} onChange={(home) => patch({ home })} />
    </div>
  )
}
