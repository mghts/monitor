export type Policy = {
  media: boolean
  quality: boolean
  public_media: boolean
  public_quality: boolean
  public_history: boolean
  notify: boolean
}

export const disabledPolicy: Policy = {
  media: false, quality: false, public_media: false, public_quality: false, public_history: false, notify: false,
}

type Target = { id: number; public: boolean }

export function canEnable(node: Target, p: Policy, key: keyof Policy) {
  switch (key) {
    case "public_media": return node.public && p.media
    case "public_quality": return node.public && p.quality
    case "public_history": return node.public && (p.public_media || p.public_quality)
    case "notify": return p.media
    default: return true
  }
}

export function changePolicies(current: Record<number, Policy>, targets: Target[], key: keyof Policy, on: boolean) {
  const nodes = { ...current }
  for (const node of targets) {
    const p = { ...(current[node.id] ?? disabledPolicy) }
    if (on && !canEnable(node, p, key)) continue
    p[key] = on
    if (!p.media) { p.public_media = false; p.notify = false }
    if (!p.quality) p.public_quality = false
    if (!p.public_media && !p.public_quality) p.public_history = false
    nodes[node.id] = p
  }
  return nodes
}

export type Config = {
  revision: number
  media_hours: number
  quality_hours: number
  history_days: number
  families: number[]
  sites: string[]
  new_nodes: Pick<Policy, "media" | "quality">
  alerts: string[]
  smtp: boolean
  blacklist: boolean
  extra_sources?: boolean
  recheck_ip: boolean
  dns_check?: boolean
  timeout: number
  retries: number
  concurrency: number
  nodes: Record<number, Policy>
}
export type Settings = { config: Config; sites: [string, string][]; keys: Record<string, boolean> }

type Area = Record<string, boolean>
type Evidence = {
  status: string
  areas?: Area
  providers?: Record<string, string>
  sources?: Record<string, boolean | null>
  [field: string]: unknown
}
export type Sample = {
  attempt?: { at: number; result: Evidence }
  dns?: "consistent" | "local_override" | null
  at: number
  result: Evidence | null
  error: string | null
  confirming: boolean
}
type Family = { media?: Record<string, Sample>; quality?: Record<string, Sample>; ip?: string | null }
type Snapshot = { families: Record<number, Family>; media_at?: number; quality_at?: number }
export type Overview = {
  nodes: Record<number, Snapshot & { state: "legacy" | "running" | "queued" | "ready" | "offline" }>
}
export type Report = Snapshot & {
  enabled: { media: boolean; quality: boolean; history: boolean }
  changes: { ts: number; family: number; kind: string; key: string; before: Evidence; after: Evidence }[]
}

export const limits = [
  ["media_hours", "流媒体周期（小时）", 1, 720],
  ["quality_hours", "IP 质量周期（小时）", 1, 720],
  ["history_days", "历史保留（天）", 1, 365],
  ["timeout", "单项超时（秒）", 3, 20],
  ["retries", "流媒体重试次数", 0, 2],
  ["concurrency", "流媒体并发数", 1, 6],
] as const

export function validate(config: Config) {
  for (const [key, label, min, max] of limits) {
    const n = config[key]
    if (!Number.isInteger(n) || n < min || n > max) return label + "需为 " + min + "–" + max + " 的整数"
  }
  if (!config.blacklist && !config.smtp && !config.extra_sources && Object.values(config.nodes).some((p) => p.quality)) {
    return "已启用 IP 质量，请至少选择一个检测项目"
  }
  if (!config.sites.length && Object.values(config.nodes).some((p) => p.media)) return "已启用流媒体检测，请至少选择一个项目"
  return ""
}

export function toggle(items: string[], key: string) {
  return items.includes(key) ? items.filter((id) => id !== key) : [...items, key]
}

export function move(items: string[], from: number, to: number) {
  if (from === to || from < 0 || from >= items.length || to < 0 || to >= items.length) return items
  const next = [...items]
  next.splice(to, 0, ...next.splice(from, 1))
  return next
}

export const sources: Record<string, string> = {
  ipwho: "ipwho.is", ipapi: "ipapi.is", abuseipdb: "AbuseIPDB", smtp: "TCP 25 出站", blacklist: "IP 黑名单",
}

const statuses: Record<string, string> = {
  available: "可用", reachable: "网页可达", restricted: "受限", catalog: "片目可见", partial: "部分可见",
  connected: "已连通", unreachable: "未连通", timeout: "连接超时", clear: "未命中", listed: "已命中", observed: "",
}
const areas: Record<string, string> = { CN: "大陆", HKMOTW: "港澳台", TW: "台湾" }
const mail: Record<string, string> = { gmail: "Gmail", outlook: "Outlook", yahoo: "Yahoo", qq: "QQ", "163": "163" }
const zones: Record<string, string> = {
  "bl.spamcop.net": "SpamCop", "psbl.surriel.com": "PSBL", "dnsbl-1.uceprotect.net": "UCEPROTECT L1",
  "truncate.gbudb.net": "GBUdb", "bl.blocklist.de": "Blocklist.de", "bl.0spam.org": "0spam",
  "bl.nordspam.com": "NordSpam", "all.s5h.net": "S5H",
}
const connection: Record<string, string> = {
  connected: "已连通", unreachable: "未连通", timeout: "连接超时", unknown: "无法判断",
}

export function qualityRows(v?: Evidence | null): [string, string][] {
  if (v?.sources) {
    const sources = v.sources
    return Object.entries(zones).filter(([key]) => Object.hasOwn(sources, key)).map(([key, name]) =>
      [name, sources[key] === true ? "已命中" : sources[key] === false ? "未命中" : "查询失败"])
  }
  if (v?.providers) {
    const providers = v.providers
    return Object.entries(mail).filter(([key]) => Object.hasOwn(providers, key)).map(([key, name]) => {
      const state = providers[key]
      return [name, Object.hasOwn(connection, state) ? connection[state] : "无法判断"]
    })
  }
  return []
}

export function qualityChanges(before: Evidence, after: Evidence) {
  const previous = new Map(qualityRows(before))
  return qualityRows(after).flatMap(([name, state]) => {
    const old = previous.get(name)
    return old && old !== state ? [name + " " + old + " → " + state] : []
  })
}

function summary(v: Evidence) {
  if (v.sources) {
    const results = Object.values(v.sources)
    const checked = results.filter(x => typeof x === "boolean").length
    const hits = results.filter(x => x === true).length
    const missing = results.length - checked
    return (hits ? "命中 " + hits + " 项" : missing ? "无法判断" : "未命中") +
      " · 已查 " + checked + "/" + results.length
  }
  if (v.providers) {
    const states = Object.values(v.providers)
    const connected = states.filter(s => s === "connected").length
    const label = connected ? "已连通" : v.status === "unreachable" ? "未连通" : "无法判断"
    return label + " · " + connected + "/" + states.length
  }
  return ""
}

function failure(reason: string) {
  const inconclusive = ["denied", "challenge", "redirect", "no_signal", "rate_limited", "not_found", "unknown", "ipv6_unsupported"]
  const label = inconclusive.includes(reason) ? "无法判断" : "检测异常"
  return label + " · " + (Object.hasOwn(errors, reason) ? errors[reason] : "原因未知")
}

const fields: Record<string, string> = {
  country: "国家或地区", city: "城市", region: "地区", asn: "ASN", asn_country: "ASN 注册地",
  organization: "组织", isp: "运营商", company_type: "机构类型", usage: "用途", asn_name: "ASN 组织",
  asn_abuse: "ASN 滥用指标", company_abuse: "机构滥用指标", registration: "注册机构", reports: "举报数",
  score: "滥用置信分", vpn: "VPN", proxy: "代理", tor: "Tor", datacenter: "数据中心",
  abuser: "滥用", crawler: "爬虫", mobile: "移动网络",
}
const errors: Record<string, string> = {
  no_exit: "未获取出口 IP", provider: "数据源请求失败", dns_error: "DNS 查询失败", ipv6_unsupported: "不支持 IPv6",
  no_route: "协议不可用或无路由", tls: "TLS 校验或握手失败", refused: "连接被拒绝",
  network: "网络异常", rate_limited: "请求受限", server: "服务异常", redirect: "重定向无法确认",
  denied: "请求被拒绝", not_found: "页面不存在", http: "HTTP 异常", challenge: "触发验证",
  too_large: "响应过大", no_signal: "缺少判定依据", timeout: "请求超时", unknown: "未获得结果",
}

export function describe(v: Evidence, quality = false, site = "") {
  const counts = summary(v)
  if (counts) return counts
  const parts = [statuses[v.status] ?? "未知"]
  if (v.status === "restricted" && ["disney", "prime", "claude", "tvb", "youtube"].includes(site)) parts[0] = "地区受限"
  if (quality) {
    for (const [key, label] of Object.entries(fields)) {
      const value = v[key]
      if (value != null) parts.push(label + " " + (value === true ? "是" : value === false ? "否" : value))
    }
  } else {
    if (v.region) parts.push(String(v.region))
    if (v.value) parts.push(String(v.value))
    if (v.areas) {
      for (const [key, ok] of Object.entries(v.areas)) parts.push((areas[key] ?? key) + (ok ? " ✓" : " ×"))
    }
  }
  return parts.filter(Boolean).join(" · ") || "未知"
}

export function sampleText(s: Sample | undefined, quality = false, site = "") {
  if (!s) return "—"
  const signal = s.result && describe(s.result, quality, site)
  if (s.error) {
    const current = s.attempt && summary(s.attempt.result)
    return (current ? current + " · " + (errors[s.error] ?? "未知") : failure(s.error)) + (signal ? " · 上次 " + signal : "")
  }
  const dns = s.dns === "consistent" ? " · 解析一致" : s.dns === "local_override" ? " · 疑似本地分流" : ""
  return (signal ?? "未知") + (s.confirming ? " · 待复检" : dns)
}

export function dateTime(ts?: number) {
  return ts ? new Date(ts * 1000).toLocaleString("zh-CN", { hour12: false }) : "暂无记录"
}
