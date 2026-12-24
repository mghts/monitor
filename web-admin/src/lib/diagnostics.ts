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
type Evidence = { status: string; areas?: Area; [key: string]: string | number | boolean | Area | undefined }
export type Sample = { dns?: "consistent" | "local_override" | null; at: number; result: Evidence | null; error: string | null; confirming: boolean }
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
  ipwho: "ipwho.is", ipapi: "ipapi.is", abuseipdb: "AbuseIPDB", smtp: "TCP 25 出站", blacklist: "SpamCop 黑名单",
}

const statuses: Record<string, string> = {
  available: "可用", reachable: "网页可达", restricted: "受限", catalog: "片目可见", partial: "部分可见",
  connected: "已连通", unreachable: "未连通", timeout: "连接超时", clear: "未命中", listed: "已命中", observed: "",
}
const areas: Record<string, string> = { CN: "大陆", HKMOTW: "港澳台", TW: "台湾" }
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
  too_large: "响应过大", no_signal: "缺少判定依据", timeout: "请求超时", unknown: "未知",
}

export function describe(v: Evidence, quality = false) {
  const parts = [statuses[v.status] ?? "未知"]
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

export function sampleText(s: Sample | undefined, quality = false) {
  if (!s) return "—"
  const signal = s.result && describe(s.result, quality)
  if (s.error) return (errors[s.error] ?? "未知") + (signal ? " · 上次 " + signal : "")
  const dns = s.dns === "consistent" ? " · 解析一致" : s.dns === "local_override" ? " · 疑似本地分流" : ""
  return (signal ?? "未知") + (s.confirming ? " · 待复检" : dns)
}

export function dateTime(ts?: number) {
  return ts ? new Date(ts * 1000).toLocaleString("zh-CN", { hour12: false }) : "暂无记录"
}
