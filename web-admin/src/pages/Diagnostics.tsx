import { useEffect, useState } from "react"
import { toast } from "sonner"

import { Field, Segments, SwitchRow } from "@/components/common"
import { SitePicker } from "@/components/ThemeChecks"
import { DiagnosticResults } from "@/components/DiagnosticResults"
import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import { api, type Node } from "@/lib/api"
import { canEnable, changePolicies, disabledPolicy, limits, sources, validate, type Config, type Policy, type Settings } from "@/lib/diagnostics"

const sections = [
  { key: "overview", label: "检测概览" }, { key: "nodes", label: "节点设置" },
  { key: "schedule", label: "检测设置" }, { key: "quality", label: "IP 质量" },
  { key: "alerts", label: "变化通知" },
]
const columns: [keyof Policy, string][] = [
  ["media", "流媒体"], ["quality", "IP 质量"], ["public_media", "公开流媒体"],
  ["public_quality", "公开 IP 质量"], ["public_history", "公开历史"], ["notify", "变化通知"],
]

type Edit = { config: Config; patch: (values: Partial<Config>) => void }

function NodeSettings({ nodes, config, patch }: Edit & { nodes: Node[] }) {
  const [query, setQuery] = useState("")
  const filtered = nodes.filter((n) => (n.name + " " + n.group).toLowerCase().includes(query.trim().toLowerCase()))
  const [ids, select] = useState<Set<number>>(new Set())
  const [item, setItem] = useState<keyof Policy>("media")
  const selected = filtered.filter((n) => ids.has(n.id))
  const eligible = selected.filter((n) => canEnable(n, config.nodes[n.id] ?? disabledPolicy, item))
  const turn = (targets: Node[], key: keyof Policy, on: boolean) =>
    patch({ nodes: changePolicies(config.nodes, targets, key, on) })
  return (
    <>
      <Card className="gap-3 p-4">
        <h3 className="text-sm font-medium">新节点自动加入</h3>
        <p className="text-xs leading-relaxed text-muted-foreground">
          默认适用于手动添加和自动注册的新服务器，修改后仅影响后续新增节点。有对应检测项目时，Agent 会自动访问所选服务。新节点默认不公开结果、不发送通知。
        </p>
        <div className="flex flex-wrap gap-5">
          <SwitchRow label="自动加入流媒体检测" checked={config.new_nodes.media}
            onChange={(media) => patch({ new_nodes: { ...config.new_nodes, media } })} />
          <SwitchRow label="自动加入 IP 质量检测" checked={config.new_nodes.quality}
            onChange={(quality) => patch({ new_nodes: { ...config.new_nodes, quality } })} />
        </div>
      </Card>
      <Card className="gap-4 overflow-hidden py-4">
        <div className="space-y-3 px-4">
          <h3 className="text-sm font-medium">检测与访客权限</h3>
          <p className="text-xs leading-relaxed text-muted-foreground">
            保存后自动调度。访客只能查看公开节点中获准公开的检测项。公开历史仅包含这些项目的变化，完整出口 IP 仅管理员可见。
          </p>
          <div className="flex flex-wrap items-center gap-3">
            <Input className="max-w-xs" value={query} onChange={(e) => { setQuery(e.target.value); select(new Set()) }}
              aria-label="筛选节点" placeholder="搜索节点名称或分组" />
            <label className="flex items-center gap-2 text-sm">
              <input type="checkbox" className="size-4 accent-primary" disabled={!filtered.length}
                checked={filtered.length > 0 && selected.length === filtered.length}
                ref={(el) => { if (el) el.indeterminate = selected.length > 0 && selected.length < filtered.length }}
                onChange={(e) => select(new Set(e.target.checked ? filtered.map((n) => n.id) : []))} />
              全选筛选结果（{filtered.length}）
            </label>
          </div>
          {!!selected.length && <div className="flex flex-wrap items-center gap-2 rounded-lg bg-muted/60 p-3 text-sm">
            <span>已选 {selected.length} 台</span>
            <select className="rounded-md border bg-card px-2 py-1.5" aria-label="批量设置项目" value={item}
              onChange={(e) => setItem(e.target.value as keyof Policy)}>
              {columns.map(([key, label]) => <option key={key} value={key}>{label}</option>)}
            </select>
            <Button size="sm" disabled={!eligible.length} onClick={() => turn(selected, item, true)}>批量开启</Button>
            <Button size="sm" variant="outline" onClick={() => turn(selected, item, false)}>批量关闭</Button>
            {eligible.length < selected.length && <span className="text-xs text-muted-foreground">
              开启时跳过 {selected.length - eligible.length} 台不满足条件的节点
            </span>}
          </div>}
        </div>
        {filtered.length ? (
          <Table className="max-sm:block">
            <TableHeader className="max-sm:hidden"><TableRow>
              <TableHead className="sticky left-0 bg-card pl-4">节点</TableHead>
              {columns.map(([key, label]) => <TableHead key={key} className="text-center">{label}</TableHead>)}
            </TableRow></TableHeader>
            <TableBody className="max-sm:block">{filtered.map((n) => {
              const p = config.nodes[n.id] ?? disabledPolicy
              return (
                <TableRow key={n.id} className="max-sm:grid max-sm:grid-cols-2 max-sm:px-2 max-sm:py-2">
                  <TableCell className="col-span-2 bg-card pl-4 max-sm:flex max-sm:items-center max-sm:justify-between max-sm:pl-2 sm:sticky sm:left-0">
                    <label className="flex min-w-0 items-center gap-2 font-medium">
                      <input type="checkbox" className="size-4 shrink-0 accent-primary" checked={ids.has(n.id)} aria-label={"选择 " + n.name}
                        onChange={(e) => {
                          const next = new Set(ids)
                          if (e.target.checked) next.add(n.id)
                          else next.delete(n.id)
                          select(next)
                        }} />
                      <span title={n.name} className="max-w-40 truncate">{n.name}</span>
                    </label>
                    <span className="text-xs text-muted-foreground">{n.public ? "公开节点" : "私有节点"}</span>
                  </TableCell>
                  {columns.map(([key, label]) => (
                    <TableCell className="text-center max-sm:flex max-sm:items-center max-sm:justify-between" key={key}>
                      <span className="text-xs sm:hidden">{label}</span>
                      <Switch size="sm" aria-label={n.name + " " + label} checked={p[key]} disabled={!canEnable(n, p, key) && !p[key]} onCheckedChange={(on) => turn([n], key, on)} />
                    </TableCell>
                  ))}
                </TableRow>
              )
            })}</TableBody>
          </Table>
        ) : <p className="p-4 text-center text-sm text-muted-foreground">{nodes.length ? "没有匹配的节点" : "请先添加节点"}</p>}
      </Card>
    </>
  )
}

function Schedule({ config, patch, sites }: Edit & { sites: Settings["sites"] }) {
  return (
    <>
      <Card className="gap-5 p-5">
        <Field label="检测协议">
          <Segments label="检测协议" value={config.families.join(",")} onPick={(value) => patch({ families: value.split(",").map(Number) })}
            options={[{ key: "4,6", label: "双栈" }, { key: "4", label: "仅 IPv4" }, { key: "6", label: "仅 IPv6" }]} />
        </Field>
        <div className="grid gap-4 sm:grid-cols-3">
          {limits.map(([key, label, min, max]) => (
            <Field key={key} label={label} hint={"范围 " + min + "–" + max}>
              <Input aria-label={label} type="number" min={min} max={max} step={1}
                value={Number.isNaN(config[key]) ? "" : config[key]} onChange={(e) => patch({ [key]: e.target.valueAsNumber })} />
            </Field>
          ))}
        </div>
        <SwitchRow label="节点 IP 变化后重新检测" hint="Hub 发现节点上报的地址或连接地址变化时，重新检测已启用的项目。"
          checked={config.recheck_ip} onChange={(recheck_ip) => patch({ recheck_ip })} />
        <SwitchRow label="比对 DNS 解析" hint="向 Cloudflare 公共 DNS 查询已检测的平台域名。解析一致可作为原生访问的参考，本地地址覆盖可能表示 DNS 分流。仅凭 CDN 地址不同无法判断解锁方式。"
          checked={config.dns_check ?? false} onChange={(dns_check) => patch({ dns_check })} />
      </Card>
      <SitePicker label="流媒体与服务" sites={sites} selected={config.sites} onChange={(keys) => patch({
        sites: keys, alerts: config.alerts.filter((id) => keys.includes(id)),
      })} />
      <p className="text-xs text-muted-foreground">停用后该项目会隐藏并取消变化通知。重新启用后将沿用各主题的展示设置。</p>
    </>
  )
}

function Quality({ config, patch, stored, keys, change }: Edit & {
  stored: Settings["keys"]; keys: Record<string, string>; change: (k: string, value?: string) => void
}) {
  return (
    <>
      <Card className="gap-5 p-5">
        <h3 className="text-sm font-medium">检测项目</h3>
        <p className="text-xs text-muted-foreground">启用 IP 质量后，Agent 通过 ipify 获取公网出口，失败时尝试 icanhazip.com。</p>
        <SwitchRow label="IP 黑名单" hint="通过 Google Public DNS 查询 SpamCop，失败时改用 Cloudflare。仅检测 IPv4。"
          checked={config.blacklist} onChange={(blacklist) => patch({ blacklist })} />
        <SwitchRow label="TCP 25 端口出站" hint="Agent 尝试与 Gmail 收件服务器建立 TCP 连接，不发送邮件。未连通可能是超时或远端不可用。"
          checked={config.smtp} onChange={(smtp) => patch({ smtp })} />
        <SwitchRow label="额外 IP 数据源" hint="默认关闭。开启后，Hub 会向 ipwho.is 和 ipapi.is 提交出口 IP 查询归属和风险。配置密钥后还会查询 AbuseIPDB。"
          checked={!!config.extra_sources} onChange={(extra_sources) => patch({ extra_sources })} />
      </Card>
      <Card className="gap-4 p-5">
        <div className="space-y-2">
          <h3 className="text-sm font-medium">数据源与密钥</h3>
          <p className="text-xs leading-relaxed text-muted-foreground">
            下列密钥仅在开启额外 IP 数据源后使用。
            ipapi.is 可填写密钥增强查询。AbuseIPDB 填写密钥后才会查询。密钥保存在 Hub 数据库，已保存的值不会回传。
          </p>
        </div>
        {Object.entries(stored).map(([key, set]) => {
          const clearing = keys[key] === ""
          const label = sources[key] + " API Key"
          return (
            <Field key={key} label={label}>
              <div className="flex gap-2">
                <Input type="password" aria-label={label} autoComplete="new-password" maxLength={256} disabled={clearing}
                  placeholder={clearing ? "保存后清除" : set ? "已配置，留空不变" : "未配置，可选"}
                  value={keys[key] ?? ""} onChange={(e) => change(key, e.target.value || undefined)} />
                {set && <Button variant="outline" onClick={() => change(key, clearing ? undefined : "")}>{clearing ? "撤销清除" : "清除密钥"}</Button>}
              </div>
            </Field>
          )
        })}
      </Card>
    </>
  )
}

export function Diagnostics({ nodes, notifications }: { nodes: Node[]; notifications: boolean }) {
  const [selection, select] = useState<{ notifications: boolean; tab: string }>()
  const tab = selection?.notifications === notifications ? selection.tab : notifications ? "alerts" : "overview"
  const setTab = (next: string) => select({ notifications, tab: next })
  const [saved, setSaved] = useState<Settings>()
  const [draft, setDraft] = useState<Config>()
  const [keys, setKeys] = useState<Record<string, string>>({})
  const [error, setError] = useState("")
  const [version, reload] = useState(0)
  const [busy, setBusy] = useState(false)
  const dirty = !!draft || !!Object.keys(keys).length
  const nodeIds = nodes.map((n) => n.id).join(",")

  useEffect(() => {
    const controller = new AbortController()
    api<Settings>("/diagnostics/settings", { signal: AbortSignal.any([controller.signal, AbortSignal.timeout(15000)]) })
      .then((data) => { if (!controller.signal.aborted) { setSaved(data); setError("") } })
      .catch((e: Error) => { if (!controller.signal.aborted) setError(e.message) })
    return () => controller.abort()
  }, [version, nodeIds])
  useEffect(() => {
    if (!dirty) return
    const warn = (e: BeforeUnloadEvent) => { e.preventDefault(); e.returnValue = true }
    window.addEventListener("beforeunload", warn)
    return () => window.removeEventListener("beforeunload", warn)
  }, [dirty])

  if (!saved) return error ? <div className="space-y-3 text-sm"><p role="alert">{error}</p><Button variant="outline" onClick={() => reload(version + 1)}>重试</Button></div>
    : <p className="text-sm text-muted-foreground">读取检测设置…</p>

  const config = draft ?? saved.config
  const patch = (values: Partial<Config>) => {
    setError("")
    setDraft({ ...config, ...values })
  }
  const sites = saved.sites.filter(([key]) => config.sites.includes(key))
  const invalid = validate(config)
  const reset = () => { setDraft(undefined); setKeys({}); setError("") }

  async function save(previous: Settings) {
    if (busy || invalid) return
    setBusy(true)
    try {
      const data = await api<{ config: Config }>("/diagnostics/settings", {
        method: "PUT", body: JSON.stringify({ config, keys }), signal: AbortSignal.timeout(15000),
      })
      const status = { ...previous.keys }
      for (const [key, value] of Object.entries(keys)) status[key] = !!value
      setSaved({ ...previous, config: data.config, keys: status })
      reset()
      toast.success("检测设置已保存")
    } catch (e) {
      setError((e as Error).message)
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="space-y-4">
      <Segments label="网络检测" value={tab} options={sections} onPick={setTab} />
      {dirty && (
        <div className="sticky top-16 z-10 flex flex-wrap items-center gap-2 rounded-lg border bg-card p-3 shadow-sm">
          <span role="status" className="mr-auto text-sm">{error || invalid || (tab === "overview" ? "检测使用已保存的设置" : "有未保存的更改")}</span>
          <Button size="sm" variant="outline" disabled={busy} onClick={() => { reset(); if (error) reload(version + 1) }}>放弃更改</Button>
          <Button size="sm" disabled={busy || !!invalid} onClick={() => save(saved)}>{busy ? "保存中…" : "保存设置"}</Button>
        </div>
      )}
      <fieldset disabled={busy} className="min-w-0 space-y-4">
        {tab === "overview" && <DiagnosticResults key={saved.config.revision} settings={saved} nodes={nodes} configure={() => setTab("nodes")} />}
        {tab === "nodes" && <NodeSettings nodes={nodes} config={config} patch={patch} />}
        {tab === "schedule" && <Schedule config={config} patch={patch} sites={saved.sites} />}
        {tab === "quality" && <Quality config={config} patch={patch} stored={saved.keys} keys={keys} change={(key, value) => {
          const next = { ...keys }
          if (value === undefined) delete next[key]
          else next[key] = value
          setKeys(next)
        }} />}
        {tab === "alerts" && <>
          <Card className="gap-2 p-5 text-sm">
            <h3 className="font-medium">解锁状态与地区变化</h3>
            <p className="text-muted-foreground">在节点设置中开启变化通知，再选择关注的平台。Hub 在至少 60 秒后复检，确认变化后合并发送。首次结果和单次失败不触发通知。</p>
            <p className="text-muted-foreground">使用<a href="/admin/notify" className="mx-1 text-foreground underline underline-offset-4">通知设置</a>中的 Telegram 和 Webhook 渠道。事件名为 <code>unlock_change</code>。</p>
          </Card>
          <SitePicker label="通知项目" sites={sites} selected={config.alerts} onChange={(alerts) => patch({ alerts })} />
        </>}
      </fieldset>
    </div>
  )
}
