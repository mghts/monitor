import { useCallback, useEffect, useState } from "react"
import { ChevronRight } from "lucide-react"
import { toast } from "sonner"

import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { Switch } from "@/components/ui/switch"

import { OptionRow } from "@/components/common"
import { api, behind, type Node, outdatedAgents } from "@/lib/api"

export type Versions = { hub: string; hub_latest: string; agent_latest: string; notice: boolean }

/**
 * What is running and what is published. Read once per panel load. The hub
 * shares a successful GitHub lookup across reloads within one minute.
 *
 * A hub that cannot reach github.com answers with empty latest fields, which
 * render as no update rather than as an error.
 */
export function useVersions() {
  const [versions, setVersions] = useState<Versions | null>(null)
  const load = useCallback(() => api<Versions>("/version").then(setVersions).catch(() => {}), [])
  useEffect(() => { load() }, [load])
  return { versions, reload: load }
}

const releaseUrl = (repo: string, version: string) => `https://github.com/mghts/${repo}/releases/tag/v${version}`

type UpgradePhase = "waiting" | "active" | "complete" | "failed"
type UpgradeStatus = {
  eligible: number
  job: {
    version: string
    running: boolean
    paused: boolean
    nodes: { id: number; name: string; phase: UpgradePhase }[]
  } | null
}

const phaseLabel: Record<UpgradePhase, string> = { waiting: "待升级", active: "执行中", complete: "已升级", failed: "失败或超时" }

function ManagedUpgrades({ target, hasPending }: { target: string; hasPending: boolean }) {
  const [status, setStatus] = useState<UpgradeStatus | null>(null)
  const [statusUnavailable, setStatusUnavailable] = useState(false)
  const [busy, setBusy] = useState(false)
  useEffect(() => {
    // Never let a slow poll overwrite a newer result or the state after a change.
    if (busy) return
    let pending: AbortController | null = null
    let timer: number | undefined
    const refresh = async () => {
      const request = new AbortController()
      pending = request
      const deadline = window.setTimeout(() => request.abort(), 15_000)
      try {
        const next = await api<UpgradeStatus>(`/agent-upgrades?version=${encodeURIComponent(target)}`, { signal: request.signal })
        if (pending !== request) return
        setStatus(next)
        setStatusUnavailable(false)
      } catch {
        if (pending === request) setStatusUnavailable(true)
      } finally {
        window.clearTimeout(deadline)
        if (pending === request) {
          pending = null
          timer = window.setTimeout(refresh, 5000)
        }
      }
    }
    const stop = () => {
      pending?.abort()
      pending = null
      window.clearTimeout(timer)
    }
    const visibility = () => {
      stop()
      if (!document.hidden) void refresh()
    }
    visibility()
    document.addEventListener("visibilitychange", visibility)
    return () => {
      document.removeEventListener("visibilitychange", visibility)
      stop()
    }
  }, [target, busy])

  async function change(pause: boolean) {
    setBusy(true)
    try {
      await api("/agent-upgrades", pause
        ? { method: "DELETE" }
        : { method: "POST", body: JSON.stringify({ version: target }) })
      // Controls remain disabled until the new poll confirms the change.
      setStatus(null)
    } catch (error) {
      toast.error((error as Error).message)
    } finally {
      setBusy(false)
    }
  }

  const job = status?.job
  const eligible = status?.eligible ?? 0
  const showControls = hasPending || eligible > 0 || job?.running || busy
  if (!showControls && !job) return null

  let summary = "正在检查可后台升级的节点…"
  if (statusUnavailable) {
    summary = "暂时无法查询后台升级状态。"
  } else if (job?.running) {
    summary = job.paused ? "等待执行中的节点完成。" : "节点会在收到任务后并行升级。"
  } else if (status) {
    summary = eligible > 0 ? `${eligible} 台在线节点可后台升级` : "暂无可后台升级的在线节点。"
  }

  return (
    <div className="space-y-3 border-t pt-4">
      {showControls && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="text-xs text-muted-foreground" role="status">{summary}</p>
          {job?.running && !job.paused && job.nodes.some((node) => node.phase === "waiting") && (
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => void change(true)}>暂停后续升级</Button>
          )}
          {!job?.running && (eligible > 0 || busy) && (
            <Button size="sm" disabled={busy || !target || statusUnavailable} onClick={() => void change(false)}>
              {busy ? "准备安装包…" : "一键升级"}
            </Button>
          )}
        </div>
      )}
      {job && (
        <details className="text-xs">
          <summary className="cursor-pointer">
            v{job.version} · {job.paused ? "已暂停 · " : ""}
            {Object.entries(phaseLabel).map(([phase, label]) =>
              `${label} ${job.nodes.filter((node) => node.phase === phase).length}`).join(" · ")}
          </summary>
          <ul className="mt-2 max-h-40 space-y-1 overflow-auto text-muted-foreground">
            {job.nodes.map((node) => <li key={node.id}>{node.name} · {phaseLabel[node.phase]}</li>)}
          </ul>
        </details>
      )}
    </div>
  )
}

/** `v1.2.0 → v1.3.0` when something is published, the running version alone otherwise. */
function VersionPair({ current, latest }: { current: string; latest: string }) {
  if (!behind(current, latest)) {
    return <span className="text-xs text-muted-foreground">{latest ? `已是最新 v${current}` : `当前 v${current}`}</span>
  }
  return (
    <span className="text-xs text-muted-foreground">
      v{current} <span className="px-0.5">→</span>
      <span className="ml-0.5 font-medium text-foreground">v{latest}</span>
    </span>
  )
}

/** Outdated nodes grouped by the version they run, oldest first. */
function byVersion(nodes: Node[]): [string, Node[]][] {
  const groups = new Map<string, Node[]>()
  for (const n of nodes) {
    const group = groups.get(n.agent_version)
    if (group) group.push(n)
    else groups.set(n.agent_version, [n])
  }
  return [...groups].sort(([a], [b]) => a.localeCompare(b, undefined, { numeric: true }))
}

/**
 * What is published for the hub and the agents. Its own route rather than a
 * banner on the node list; the dot in the navigation is what says there is
 * something here.
 *
 * The hub card names the release alone: how to take it depends on how the hub
 * was installed, script or container, which the hub cannot tell.
 */
export function Update({ versions, reload, nodes }: {
  versions: Versions | null
  reload: () => void
  nodes: Node[]
}) {
  const [saving, setSaving] = useState(false)
  if (!versions) return null
  const outdated = outdatedAgents(nodes, versions.agent_latest)
  const offline = outdated.filter((n) => !n.online).length
  const unreachable = !versions.hub_latest && !versions.agent_latest

  // Applied on the spot: one switch, and the navigation changes with it.
  async function setNotice(on: boolean) {
    setSaving(true)
    try {
      await api("/settings", { method: "PUT", body: JSON.stringify({ update_notice: on ? "on" : "off" }) })
      reload()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="space-y-4">
      {unreachable && (
        <Card className="p-5">
          <p className="text-sm text-muted-foreground">
            未能从 api.github.com 获取版本。此请求需要 Hub 直连 GitHub。
          </p>
        </Card>
      )}

      <Card className="gap-4 p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="text-sm font-medium">hub</h3>
          <div className="flex items-center gap-3">
            <VersionPair current={versions.hub} latest={versions.hub_latest} />
            {behind(versions.hub, versions.hub_latest) && (
              <Button size="sm" variant="ghost" asChild>
                <a href={releaseUrl("monitor", versions.hub_latest)} target="_blank" rel="noreferrer">
                  发布说明
                </a>
              </Button>
            )}
          </div>
        </div>
      </Card>

      <Card className="gap-4 p-5">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 className="text-sm font-medium">agent</h3>
          <div className="flex flex-wrap items-center gap-3 text-xs text-muted-foreground">
            <span>
              {versions.agent_latest
                ? outdated.length
                  ? <>最新 v{versions.agent_latest} · <span className="font-medium text-foreground">{outdated.length} 台待升级</span></>
                  : `全部已是最新 v${versions.agent_latest}`
                : "查不到版本"}
            </span>
            {versions.agent_latest && (
              <Button size="sm" variant="ghost" asChild>
                <a href={releaseUrl("agent", versions.agent_latest)} target="_blank" rel="noreferrer">
                  发布说明
                </a>
              </Button>
            )}
          </div>
        </div>
        <ManagedUpgrades key={versions.agent_latest} target={versions.agent_latest} hasPending={outdated.length > 0} />
        {outdated.length > 0 && (
          <details className="group border-t pt-3">
            <summary className="flex cursor-pointer list-none items-center justify-between gap-3 rounded-md text-xs text-muted-foreground outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50 [&::-webkit-details-marker]:hidden">
              <span className="flex items-center gap-1.5">
                <ChevronRight className="size-4 transition-transform group-open:rotate-90" />
                待升级的节点
              </span>
              {offline > 0 && <span>其中 {offline} 台离线</span>}
            </summary>
            <div className="mt-3 max-h-60 space-y-3 overflow-auto">
              {byVersion(outdated).map(([version, group]) => (
                <div key={version} className="space-y-1.5">
                  <div className="text-xs text-muted-foreground">v{version} · {group.length} 台</div>
                  <div className="flex flex-wrap gap-1.5">
                    {group.map((n) => (
                      <Badge
                        key={n.id}
                        variant="secondary"
                        className={`font-normal ${n.online ? "" : "opacity-50"}`}
                        title={n.online ? undefined : "离线"}
                      >
                        {n.name}
                      </Badge>
                    ))}
                  </div>
                </div>
              ))}
            </div>
          </details>
        )}
        {(outdated.length > 0 || !versions.agent_latest) && (
          <a
            className="self-start text-xs text-muted-foreground underline underline-offset-4 hover:text-foreground"
            href="https://github.com/mghts/monitor#从后台批量升级-agent"
            target="_blank"
            rel="noreferrer"
          >
            Agent 升级帮助
          </a>
        )}
      </Card>

      <OptionRow
        title="更新提醒"
        hint="有新版本时在导航「更新」旁显示圆点。"
        toggle
      >
        <Switch checked={versions.notice} disabled={saving} onCheckedChange={setNotice} />
      </OptionRow>
    </div>
  )
}
