import { useCallback, useEffect, useState } from "react"
import { ChevronRight, Copy } from "lucide-react"
import { toast } from "sonner"

import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { Switch } from "@/components/ui/switch"

import { Command, copy, OptionRow } from "@/components/common"
import { api, behind, type Node, outdatedAgents } from "@/lib/api"
import { agentPlatform, upgradeCommand } from "@/lib/commands"

export type Versions = { hub: string; hub_latest: string; agent_latest: string; notice: boolean }

/**
 * What is running and what is published. Read once per panel load: the hub holds
 * the answer for six hours, so this costs a GitHub lookup a few times a day at
 * most, and nothing at all while nobody opens the panel.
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

function ManagedUpgrades({ target, bootstrap }: { target: string; bootstrap: string }) {
  const [status, setStatus] = useState<UpgradeStatus | null>(null)
  const [busy, setBusy] = useState(false)
  const load = useCallback((signal?: AbortSignal) =>
    api<UpgradeStatus>(`/agent-upgrades?version=${encodeURIComponent(target)}`, { signal }).then(setStatus), [target])

  useEffect(() => {
    const abort = new AbortController()
    const refresh = () => void load(abort.signal).catch(() => {})
    refresh()
    const ticker = window.setInterval(refresh, 5000)
    return () => {
      abort.abort()
      window.clearInterval(ticker)
    }
  }, [load])

  async function change(pause: boolean) {
    setBusy(true)
    try {
      await api("/agent-upgrades", pause
        ? { method: "DELETE" }
        : { method: "POST", body: JSON.stringify({ version: target }) })
      await load()
    } catch (error) {
      toast.error((error as Error).message)
    } finally {
      setBusy(false)
    }
  }

  const job = status?.job
  return (
    <div className="space-y-3 border-t pt-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h4 className="text-sm font-medium">后台批量升级</h4>
        {job?.running && !job.paused ? (
          <Button size="sm" variant="secondary" disabled={busy} onClick={() => void change(true)}>暂停后续升级</Button>
        ) : (
          <Button size="sm" disabled={busy || !target || !status?.eligible || !!job?.running} onClick={() => void change(false)}>
            {busy ? "准备安装包…" : "升级所有符合条件的节点"}
          </Button>
        )}
      </div>
      <p className="text-xs leading-relaxed text-muted-foreground">
        {target ? `目标 v${target} · ${status?.eligible ?? 0} 台在线节点可升级。` : "暂时查不到可用版本。"}
        先验证 1 台，再每批升级最多 4 台。失败会暂停后续节点，离线节点上线后可再发起。
      </p>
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
      {bootstrap && (
        <details className="text-xs text-muted-foreground">
          <summary className="cursor-pointer">首次启用后台升级</summary>
          <div className="mt-2 space-y-2">
            <p>在 Linux 节点上以 root 执行一次。沿用原有地址、token 和设置。</p>
            <Command>{bootstrap}</Command>
            <Button size="sm" variant="secondary" onClick={() => copy(bootstrap)}>
              <Copy className="size-4" /> 复制启用命令
            </Button>
          </div>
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
  for (const n of nodes) groups.set(n.agent_version, [...(groups.get(n.agent_version) ?? []), n])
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
export function Update({ versions, reload, nodes, site, refusal }: {
  versions: Versions | null
  reload: () => void
  nodes: Node[]
  site: string
  refusal: string
}) {
  const [saving, setSaving] = useState(false)
  if (!versions) return null
  const outdated = outdatedAgents(nodes, versions.agent_latest)
  const hasNativeUpdate = outdated.some((node) => agentPlatform(node.os) !== "linux")
  const offline = outdated.filter((n) => !n.online).length
  const upgrade = refusal ? "" : upgradeCommand(site)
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
            查不到最新版本：这台 hub 连不上 api.github.com。GitHub 代理不作用于这一项。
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
          <span className="text-xs text-muted-foreground">
            {versions.agent_latest
              ? outdated.length
                ? <>最新 v{versions.agent_latest} · <span className="font-medium text-foreground">{outdated.length} 台待升级</span></>
                : `全部已是最新 v${versions.agent_latest}`
              : "查不到版本"}
          </span>
        </div>
        <ManagedUpgrades target={versions.agent_latest} bootstrap={refusal ? "" : upgradeCommand(site, true)} />
        {hasNativeUpdate && (
          <p className="text-xs leading-relaxed text-muted-foreground">
            macOS 和 Windows 节点需停止 Agent，下载并校验新版二进制，替换后用原命令启动。
            <a className="ml-1 underline" href={releaseUrl("agent", versions.agent_latest)} target="_blank" rel="noreferrer">下载新版</a>
          </p>
        )}
        {/* Also where the lookup failed: the command does not depend on it, and a
            hub that fetches agents through the GitHub proxy cannot read tags. */}
        {(outdated.length > 0 || !versions.agent_latest) && (
          <>
            <p className="text-xs leading-relaxed text-muted-foreground">
              在 Linux 节点上以 root 执行一次，沿用机器上已有的凭证和设置。
            </p>
            {upgrade ? (
              <>
                <Command>{upgrade}</Command>
                <div className="flex flex-wrap gap-2">
                  <Button size="sm" variant="secondary" onClick={() => copy(upgrade)}>
                    <Copy className="size-4" /> 复制命令
                  </Button>
                  {versions.agent_latest && (
                    <Button size="sm" variant="ghost" asChild>
                      <a href={releaseUrl("agent", versions.agent_latest)} target="_blank" rel="noreferrer">
                        发布说明
                      </a>
                    </Button>
                  )}
                  <Button size="sm" variant="ghost" asChild>
                    <a href="https://monitor-document.pages.dev/install/batch" target="_blank" rel="noreferrer">
                      批量升级的做法
                    </a>
                  </Button>
                </div>
              </>
            ) : (
              <p className="text-xs text-muted-foreground">{refusal}</p>
            )}
            {/* Collapsed until asked for, grouped by version, and bounded in height
                once open, so any number of nodes stays one line on the page. */}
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
          </>
        )}
      </Card>

      <OptionRow
        title="更新提醒"
        hint="有新版本时在导航的「更新」旁显示小圆点。关闭只是不再显示圆点，这一页照常检查"
        toggle
      >
        <Switch checked={versions.notice} disabled={saving} onCheckedChange={setNotice} />
      </OptionRow>
    </div>
  )
}
