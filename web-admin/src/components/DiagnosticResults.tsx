import { useEffect, useState } from "react"
import { Play, RefreshCw } from "lucide-react"
import { toast } from "sonner"

import { Segments } from "@/components/common"
import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import { api, type Node } from "@/lib/api"
import { dateTime, describe, qualityChanges, qualityRows, sampleText, sources, type Overview, type Report, type Sample, type Settings } from "@/lib/diagnostics"

const stateLabels = { legacy: "需更新 Agent", running: "检测中", queued: "已排队", ready: "就绪", offline: "离线" }

// Schedule the next read only after this one completes. Never let a request
// for a previous node (or an older poll) replace the current response.
function useResults<T>(path: string, poll: boolean) {
  const [data, setData] = useState<T>()
  const [error, setError] = useState("")
  const [version, setVersion] = useState(0)
  useEffect(() => {
    const controller = new AbortController()
    let timer: number | undefined
    async function load() {
      try {
        const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(15000)])
        const result = await api<T>(path, { signal })
        if (controller.signal.aborted) return
        setData(result)
        setError("")
      } catch (e) {
        if (!controller.signal.aborted) setError((e as Error).message)
      } finally {
        if (poll && !controller.signal.aborted) timer = window.setTimeout(load, 10000)
      }
    }
    load()
    return () => { controller.abort(); clearTimeout(timer) }
  }, [path, poll, version])
  return { data, error, refresh: () => setVersion((n) => n + 1) }
}

function Result({ sample, quality, site }: { sample?: Sample; quality?: boolean; site?: string }) {
  const state = sample?.result?.status
  const color = sample?.error || sample?.confirming || state === "partial" ? "text-near"
    : state === "restricted" || state === "listed" || state === "unreachable" ? "text-destructive"
    : state === "connected" || state === "available" || state === "clear" ? "text-emerald-700 dark:text-emerald-400"
    : !sample ? "text-muted-foreground" : ""
  return <span className={color} title={dateTime(sample?.attempt?.at ?? sample?.at)}>{sampleText(sample, quality, site)}</span>
}

function Breakdown({ sample }: { sample: Sample }) {
  const rows = qualityRows(sample.attempt?.result ?? (sample.error ? null : sample.result))
  if (!rows.length) return null
  return (
    <dl className="mt-2 grid grid-cols-1 gap-x-6 gap-y-1 rounded-md bg-muted/50 px-3 py-2 text-xs sm:col-span-full sm:grid-cols-2">
      {rows.map(([name, state]) => (
        <div key={name} className="flex items-center justify-between gap-2 py-1">
          <dt>{name}</dt>
          <dd className={state === "已命中" || state === "未连通" ? "text-destructive"
            : state === "已连通" || state === "未命中" ? "text-emerald-700 dark:text-emerald-400" : "text-near"}>
            {state}
          </dd>
        </div>
      ))}
    </dl>
  )
}

function Details({ node, settings, close }: { node: Node; settings: Settings; close: () => void }) {
  const { data, error, refresh } = useResults<Report>("/admin/nodes/" + node.id + "/diagnostics", false)
  const [view, setView] = useState("current")
  const names = { ...sources, ...Object.fromEntries(settings.sites) }
  return (
    <Dialog open onOpenChange={(open) => { if (!open) close() }}>
      <DialogContent className="min-w-0 grid-cols-1 sm:max-w-3xl">
        <DialogHeader className="pr-5">
          <DialogTitle className="break-all">{node.name}</DialogTitle>
          <DialogDescription>网页可达、片目可见均不能证明账号可用或视频可播放。时间按浏览器时区显示。</DialogDescription>
        </DialogHeader>
        <div className="flex items-center justify-between gap-2">
          <Segments label="检测记录" value={view} onPick={setView} options={[
            { key: "current", label: "最近结果" }, { key: "history", label: "变化记录" },
          ]} />
          <Button variant="outline" size="sm" onClick={refresh}><RefreshCw /> 刷新</Button>
        </div>
        {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
        {!data && !error && <p className="text-sm text-muted-foreground">读取中…</p>}
        {data && (view === "history" ? (
          <div className="divide-y text-sm">
            {!data.changes.length && <p className="py-5 text-center text-muted-foreground">尚无变化记录</p>}
            {data.changes.map((c, i) => (
              <div key={i} className="space-y-1 py-3">
                <p className="flex flex-wrap justify-between gap-1 font-medium">
                  {names[c.key] ?? c.key} · IPv{c.family}
                  <span className="text-xs font-normal text-muted-foreground">{dateTime(c.ts)}</span>
                </p>
                <p className="break-words text-muted-foreground">原值　{describe(c.before, c.kind === "quality", c.key)}</p>
                {c.kind === "quality" && qualityChanges(c.before, c.after).map(line => <p key={line} className="text-xs">{line}</p>)}
                <p className="break-words">现值　{describe(c.after, c.kind === "quality", c.key)}</p>
              </div>
            ))}
            <p className="pt-3 text-xs text-muted-foreground">仅保留发生变化的结果，最多显示最近 200 条。</p>
          </div>
        ) : (
          <>
            <div className="flex flex-wrap gap-x-5 gap-y-1 text-xs text-muted-foreground">
              {data.enabled.media && <span>流媒体检测　{dateTime(data.media_at)}</span>}
              {data.enabled.quality && <span>IP 质量检测　{dateTime(data.quality_at)}</span>}
            </div>
            {settings.config.families.map((family) => {
              const row = data.families[family]
              return (
                <section key={family} className="min-w-0 text-sm">
                  <h3 className="rounded-md bg-muted px-3 py-2 font-medium break-all">IPv{family}　{row?.ip}</h3>
                  {!row && <p className="p-3 text-muted-foreground">尚未收到结果</p>}
                  {(["quality", "media"] as const).map((kind) => (
                    <div key={kind} className="divide-y">
                      {Object.entries(row?.[kind] ?? {}).map(([k, sample]) => (
                        <div key={k} className="grid items-baseline gap-1 px-3 py-2.5 sm:grid-cols-[10rem_1fr_9rem]">
                          <span className="font-medium">{names[k] ?? k}</span>
                          <div className="wrap-anywhere"><Result site={k} sample={sample} quality={kind === "quality"} /></div>
                          <span className="text-xs text-muted-foreground sm:text-right">{sample.error && !sample.attempt && sample.at > 0 && "上次有效 · "}{dateTime(sample.attempt?.at ?? sample.at)}</span>
                          {kind === "quality" && <Breakdown sample={sample} />}
                        </div>
                      ))}
                    </div>
                  ))}
                </section>
              )
            })}
          </>
        ))}
      </DialogContent>
    </Dialog>
  )
}

export function DiagnosticResults({ nodes, settings, configure }: {
  nodes: Node[]; settings: Settings; configure: () => void
}) {
  const { data, error, refresh } = useResults<Overview>("/diagnostics", true)
  const [query, setQuery] = useState("")
  const [service, setService] = useState("")
  const [selected, setSelected] = useState<number[]>([])
  const [detail, setDetail] = useState<number>()
  const [busy, setBusy] = useState(false)
  const [protocol, setProtocol] = useState(String(settings.config.families[0]))
  const cfg = settings.config
  const enabled = (id: number) => cfg.nodes[id]?.media || cfg.nodes[id]?.quality
  const ready = (id: number) => enabled(id) && data?.nodes[id]?.state === "ready"
  const filtered = nodes.filter((node) => (node.name + " " + node.group).toLowerCase().includes(query.trim().toLowerCase()))
  const eligible = filtered.filter((n) => ready(n.id)).map((n) => n.id)
  const picked = eligible.filter((id) => selected.includes(id))
  const active = nodes.find((n) => n.id === detail)
  const services = settings.sites.filter(([key]) => cfg.sites.includes(key))
  const sites = services.filter(([key]) => !service || service === key)
  const count = nodes.filter((n) => enabled(n.id)).length
  async function run(ids: number[]) {
    setBusy(true)
    try {
      const { queued } = await api<{ queued: number[] }>("/diagnostics/run", {
        method: "POST", body: JSON.stringify({ ids }), signal: AbortSignal.timeout(15000),
      })
      toast.success("已提交 " + queued.length + " / " + ids.length + " 个节点")
      setSelected((list) => list.filter((id) => !queued.includes(id)))
      refresh()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setBusy(false)
    }
  }

  return (
    <Card className="gap-4 overflow-hidden py-4">
      <div className="flex flex-wrap items-center justify-between gap-3 px-4">
        <div>
          <h3 className="text-sm font-medium">已启用 {count} / {nodes.length} 台</h3>
          <p className="mt-1 text-xs text-muted-foreground">每 10 秒刷新。点击节点名称查看黑名单、TCP 25 明细和变化记录。</p>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="outline" onClick={refresh}><RefreshCw /> 刷新</Button>
          {count ? (
            <Button size="sm" disabled={!picked.length || busy} onClick={() => run(picked)}><Play /> 检测所选 ({picked.length})</Button>
          ) : <Button size="sm" onClick={configure}>配置节点</Button>}
        </div>
      </div>
      {error && <p role="alert" className="px-4 text-sm text-destructive">{error}</p>}
      {count > 0 && (
        <div className="flex flex-wrap items-center justify-between gap-2 px-4">
          <Input className="max-w-xs" aria-label="搜索节点" placeholder="搜索节点名称或分组" value={query}
            onChange={(e) => { setQuery(e.target.value); setSelected([]) }} />
          <select className="h-9 max-w-full rounded-md border border-input bg-card px-2 text-sm sm:mr-auto" aria-label="筛选平台"
            value={service} onChange={(e) => setService(e.target.value)}>
            <option value="">全部平台</option>
            {services.map(([key, label]) => <option key={key} value={key}>{label}</option>)}
          </select>
          <Segments label="检测协议" value={protocol} onPick={setProtocol}
            options={cfg.families.map((f) => ({ key: String(f), label: "IPv" + f }))} />
        </div>
      )}
      {count > 0 && filtered.length ? (
        <Table>
          <TableHeader><TableRow>
            <TableHead className="sticky left-0 bg-card pl-4">
              <input type="checkbox" aria-label="选择全部可检测节点" className="mr-3 align-middle" disabled={!eligible.length}
                checked={!!eligible.length && picked.length === eligible.length}
                onChange={(e) => setSelected(e.target.checked ? eligible : [])} />
              节点
            </TableHead>
            <TableHead>状态</TableHead><TableHead>操作</TableHead>
            {cfg.blacklist && <TableHead>黑名单</TableHead>}
            {cfg.smtp && <TableHead>TCP 25</TableHead>}
            {sites.map(([k, label]) => <TableHead key={k}>{label}</TableHead>)}
          </TableRow></TableHeader>
          <TableBody>{filtered.map((n) => {
            const row = data?.nodes[n.id]
            const family = row?.families[Number(protocol)]
            return (
              <TableRow key={n.id}>
                <TableCell className="sticky left-0 bg-card pl-4">
                  <div className="flex items-center gap-3">
                    <input type="checkbox" aria-label={"选择 " + n.name} disabled={!ready(n.id)}
                      checked={picked.includes(n.id)} onChange={(e) => setSelected(e.target.checked ? [...picked, n.id] : picked.filter((i) => i !== n.id))} />
                    <button className="max-w-40 truncate font-medium underline-offset-4 enabled:underline disabled:text-muted-foreground"
                      disabled={!enabled(n.id)} title={n.name} onClick={() => setDetail(n.id)}>{n.name}</button>
                  </div>
                </TableCell>
                <TableCell>{!enabled(n.id) ? "未启用" : row ? stateLabels[row.state] : "—"}</TableCell>
                <TableCell><Button size="xs" variant="outline" disabled={busy || !ready(n.id)} onClick={() => run([n.id])}>立即检测</Button></TableCell>
                {cfg.blacklist && <TableCell><Result sample={family?.quality?.blacklist} /></TableCell>}
                {cfg.smtp && <TableCell><Result sample={family?.quality?.smtp} /></TableCell>}
                {sites.map(([k]) => <TableCell key={k}><Result site={k} sample={family?.media?.[k]} /></TableCell>)}
              </TableRow>
            )
          })}</TableBody>
        </Table>
      ) : <p className="px-5 py-10 text-center text-sm text-muted-foreground">{!nodes.length ? "请先添加节点" : count ? "没有匹配的节点" : "请先在节点设置中启用流媒体或 IP 质量检测。"}</p>}
      {active && <Details key={active.id} node={active} settings={settings} close={() => setDetail(undefined)} />}
    </Card>
  )
}
