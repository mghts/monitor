import { useRef, useState, type FormEvent, type ReactNode } from "react"
import { Upload } from "lucide-react"
import { toast } from "sonner"

import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"

import { ZoneInput } from "@/components/suggest"
import { browserOffset, browserZone, hubZoneName, utcOffset } from "@/lib/format"
import { unresolvedOf, useSettings, zonesOf } from "@/lib/settings"

// The hub's limit on each icon, which keeps both under its 64 KiB body limit.
const ICON_BYTES = 20 * 1024

const decodedBytes = (url: string) => Math.floor(((url.length - url.indexOf(",") - 1) * 3) / 4)

// `img` contained in a `side`-pixel square, centred.
function drawIcon(img: HTMLImageElement, side: number, background: string | null, type: string, quality?: number) {
  const canvas = document.createElement("canvas")
  canvas.width = canvas.height = side
  const context = canvas.getContext("2d")!
  if (background) {
    context.fillStyle = background
    context.fillRect(0, 0, side, side)
  }
  // An SVG without width and height has no intrinsic size; drawn square.
  const w = img.naturalWidth || side
  const h = img.naturalHeight || side
  const scale = side / Math.max(w, h)
  context.drawImage(img, (side - w * scale) / 2, (side - h * scale) / 2, w * scale, h * scale)
  return canvas.toDataURL(type, quality)
}

// The two icons the hub serves from one picked image: the tab icon, an SVG kept
// as it is or anything else scaled to 64 px (32 px at 2x), and the 180 px
// apple-touch-icon iOS puts on the home screen. iOS fills a transparent one
// with black, so it is drawn on white; a photo too detailed for a 20 KiB PNG
// falls back to JPEG.
async function siteIcons(file: File) {
  const url = URL.createObjectURL(file)
  try {
    const img = new Image()
    img.src = url
    await img.decode().catch(() => {
      throw new Error("无法打开图片，请选择 PNG、SVG 或 ICO")
    })
    const favicon =
      file.type === "image/svg+xml" && file.size <= ICON_BYTES
        ? await new Promise<string>((resolve, reject) => {
            const reader = new FileReader()
            reader.onload = () => resolve(String(reader.result))
            reader.onerror = () => reject(new Error("图片读取失败，请重新选择"))
            reader.readAsDataURL(file)
          })
        : drawIcon(img, 64, null, "image/png")
    let touch = drawIcon(img, 180, "#fff", "image/png")
    for (let quality = 0.9; decodedBytes(touch) > ICON_BYTES && quality > 0.3; quality -= 0.15) {
      touch = drawIcon(img, 180, "#fff", "image/jpeg", quality)
    }
    return { favicon, touch_icon: touch }
  } finally {
    URL.revokeObjectURL(url)
  }
}

function SettingRow({ id, label, note, toggle = false, children }: {
  id: string
  label: string
  note?: ReactNode
  toggle?: boolean
  children: ReactNode
}) {
  return (
    <div data-admin-setting={id} className={`grid items-start gap-x-6 gap-y-2 py-3.5 md:grid-cols-[minmax(0,1fr)_43%] ${toggle ? "grid-cols-[minmax(0,1fr)_auto]" : ""}`}>
      <div className={`min-w-0 space-y-1 ${toggle ? "pt-2.5" : "md:pt-2.5"}`}>
        {toggle ? (
          <span id={`${id}-label`} className="block text-sm leading-5 font-medium">{label}</span>
        ) : (
          <label htmlFor={id} className="block text-sm leading-5 font-medium">{label}</label>
        )}
        {note && <div id={`${id}-note`} className="text-xs leading-relaxed text-muted-foreground wrap-anywhere">{note}</div>}
      </div>
      <div className={toggle ? "flex min-h-10 items-center justify-end" : "admin-setting-control min-w-0"}>
        {children}
      </div>
    </div>
  )
}

// `onSaved` refreshes the site name in the header.
export function SettingsTab({ onSaved }: { onSaved: () => void }) {
  const { s, set, save } = useSettings()
  const iconPicker = useRef<HTMLInputElement>(null)
  const [saving, setSaving] = useState(false)
  if (!s) return null

  const zones = zonesOf(s)
  const zone = String(s.timezone ?? "")
  const hubOffset = Number(s.timezone_offset ?? 0)
  const localOffset = browserOffset()
  const localZone = hubZoneName(browserZone(), zones)
  const unresolved = unresolvedOf(s).includes(zone)
  const icon = String(s.favicon || "/favicon.svg?theme")

  const saveIcons = (icons: { favicon: string; touch_icon: string }, done: string) =>
    save(icons, done).then((ok) => {
      const link = document.querySelector<HTMLLinkElement>('link[rel="icon"]')
      if (ok && link) link.href = `/admin/favicon.svg?${Date.now()}`
    })

  async function saveSite(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    if (!s || saving) return
    setSaving(true)
    try {
      const ok = await save({
        site_name: String(s.site_name ?? ""),
        custom_head: String(s.custom_head ?? ""),
        retention_days: String(s.retention_days || "30"),
        github_proxy: String(s.github_proxy ?? ""),
        timezone: zone.trim(),
        origin_cdn_only: s.origin_cdn_only === "on" ? "on" : "off",
        public_page: s.public_page === "off" ? "off" : "on",
      })
      if (ok) onSaved()
    } finally {
      setSaving(false)
    }
  }

  return (
    <form data-admin-settings className="w-full max-w-4xl" noValidate onSubmit={saveSite}>
      <Card className="gap-0 overflow-hidden p-0 shadow-none">
        <section aria-labelledby="site-settings-title">
          <h2 id="site-settings-title" className="border-b bg-muted/45 px-4 py-3 text-sm leading-5 font-semibold sm:px-5">站点</h2>
          <div className="divide-y px-4 sm:px-5">
            <SettingRow id="site-name" label="站点名称">
              <Input id="site-name" value={String(s.site_name ?? "")}
                onChange={(e) => set("site_name", e.target.value)} placeholder="Monitor" />
            </SettingRow>
            <SettingRow id="site-icon" label="站点图标" note="选择后立即生效。">
              <div className="flex flex-wrap items-center gap-2">
                <div className="flex size-10 shrink-0 items-center justify-center rounded-md border bg-background">
                  <img src={icon} alt="" className="size-6 object-contain" />
                </div>
                <Button id="site-icon" type="button" variant="outline" className="h-10 shadow-none"
                  aria-label="更换图标" aria-describedby="site-icon-note" onClick={() => iconPicker.current?.click()}>
                  <Upload /> 更换图标
                </Button>
                {s.favicon && (
                  <Button type="button" variant="ghost" className="h-10"
                    onClick={() => saveIcons({ favicon: "", touch_icon: "" }, "已恢复主题图标")}>
                    恢复默认
                  </Button>
                )}
              </div>
              <input
                ref={iconPicker}
                type="file"
                accept="image/png,image/x-icon,image/svg+xml,image/webp,image/jpeg,image/gif,.ico"
                className="hidden"
                onChange={(e) => {
                  const file = e.target.files?.[0]
                  e.target.value = ""
                  if (!file) return
                  siteIcons(file).then(
                    (icons) => saveIcons(icons, "图标已更新"),
                    (error: Error) => toast.error(error.message),
                  )
                }}
              />
            </SettingRow>
            <SettingRow id="site-timezone" label="时区" note="影响每日流量、到期和通知。">
              <ZoneInput
                inputId="site-timezone"
                descriptionId="site-timezone-note"
                zones={zones}
                empty={s.timezone_system ? `系统时区（${s.timezone_system}）` : "系统时区"}
                value={zone}
                onChange={(value) => set("timezone", value)}
              />
              {unresolved && <p className="mt-2 text-xs text-near">{zone} 不可用，已按系统时区计算。</p>}
              {hubOffset !== localOffset && (
                <div className="mt-2 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
                  <span>Hub {utcOffset(hubOffset)} · 本机 {utcOffset(localOffset)}</span>
                  {localZone && zone !== localZone && (
                    <Button type="button" size="xs" variant="outline" className="shadow-none" onClick={() => set("timezone", localZone)}>
                      用本机时区
                    </Button>
                  )}
                </div>
              )}
            </SettingRow>
            <SettingRow id="site-retention" label="历史保留天数" note="1–365 天，累计流量长期保留。">
              <Input id="site-retention" aria-describedby="site-retention-note" type="number" min={1} max={365}
                value={String(s.retention_days ?? "")}
                onChange={(e) => set("retention_days", e.target.value)} placeholder="30" />
            </SettingRow>
            <SettingRow id="site-custom-head" label="自定义 Header" note="插入状态页的 HTML &lt;head&gt;，支持样式、元信息和脚本。留空并保存可停用。">
              <textarea id="site-custom-head" aria-describedby="site-custom-head-note" rows={5}
                className="min-h-24 resize-y rounded-md border px-3 py-2 font-mono" spellCheck={false}
                value={String(s.custom_head ?? "")} onChange={(e) => set("custom_head", e.target.value)} />
            </SettingRow>
          </div>
        </section>
        <section aria-labelledby="access-settings-title">
          <h2 id="access-settings-title" className="border-y bg-muted/45 px-4 py-3 text-sm leading-5 font-semibold sm:px-5">访问与代理</h2>
          <div className="divide-y px-4 sm:px-5">
            <SettingRow id="public-page" label="公开状态页" note="关闭后须登录查看。" toggle>
              <Switch id="public-page" aria-labelledby="public-page-label" aria-describedby="public-page-note"
                checked={s.public_page !== "off"} onCheckedChange={(on) => set("public_page", on ? "on" : "off")} />
            </SettingRow>
            <SettingRow id="cloudflare-ip" label="信任 Cloudflare 访客 IP" toggle note={
              <>
                <p>仅在使用 Cloudflare Tunnel 或校验回源密钥时开启。</p>
                <p className="mt-1">当前 IP <code className="ml-1 font-mono text-foreground select-all">{String(s.your_address ?? "未知")}</code></p>
              </>
            }>
              <Switch id="cloudflare-ip" aria-labelledby="cloudflare-ip-label" aria-describedby="cloudflare-ip-note"
                checked={s.origin_cdn_only === "on"} onCheckedChange={(on) => set("origin_cdn_only", on ? "on" : "off")} />
            </SettingRow>
            <SettingRow id="github-proxy" label="GitHub 代理" note="留空直连。请使用可信代理。">
              <Input id="github-proxy" aria-describedby="github-proxy-note"
                value={String(s.github_proxy ?? "")}
                onChange={(e) => set("github_proxy", e.target.value)} placeholder="https://proxy.example.com" />
            </SettingRow>
          </div>
        </section>
        <div className="flex justify-end border-t px-4 py-3 sm:px-5">
          <Button type="submit" className="h-10 min-w-20" disabled={saving}>{saving ? "保存中…" : "保存"}</Button>
        </div>
      </Card>
    </form>
  )
}
