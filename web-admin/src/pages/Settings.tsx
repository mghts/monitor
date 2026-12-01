import { useRef } from "react"
import { Upload } from "lucide-react"
import { toast } from "sonner"

import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { Input } from "@/components/ui/input"

import { Field, SwitchRow } from "@/components/common"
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

// `onSaved` refreshes what the header shows, the site name among it.
export function SettingsTab({ onSaved }: { onSaved: () => void }) {
  const { s, set, save } = useSettings()
  const iconPicker = useRef<HTMLInputElement>(null)
  if (!s) return null
  const cdnOnly = s.origin_cdn_only === "on"
  // The offset dates follow now against this browser's: a hub on UTC by
  // accident starts "today" at the wrong hour without any other sign.
  const hubOffset = Number(s.timezone_offset ?? 0)
  const here = hubZoneName(browserZone(), zonesOf(s))
  const offZone = hubOffset !== browserOffset()
  // Applied on its own, as soon as a file is picked: a picked file is already a
  // decision, and the form's save button below is easy to miss for it.
  const saveIcons = (icons: { favicon: string; touch_icon: string }, done: string) =>
    save(icons, done).then((ok) => {
      // The tab's icon is cached under its fixed URL; a new query fetches the
      // one just saved.
      const link = document.querySelector<HTMLLinkElement>('link[rel="icon"]')
      if (ok && link) link.href = `/admin/favicon.svg?${Date.now()}`
    })

  return (
    <div className="space-y-4">
      <Card className="gap-4 p-5">
        <div className="grid gap-4 sm:grid-cols-2">
          <Field label="站点名称">
            <Input value={String(s.site_name ?? "")} onChange={(e) => set("site_name", e.target.value)} placeholder="Monitor" />
          </Field>
          <Field
            label="历史数据保留天数"
            hint="保留 1–365 天，逾期自动清理。累计流量保留。"
            helpWidth="max-w-66 min-[408px]:max-w-94"
            help={<p>默认保留 30 天。最近 7 天按分钟保存，更早的记录按小时汇总。</p>}
          >
            <Input
              type="number"
              value={String(s.retention_days ?? "")}
              onChange={(e) => set("retention_days", e.target.value)}
              placeholder="30"
            />
          </Field>
          <Field label="站点图标" hint="用于标签页、书签和主屏幕。选择后立即生效。">
            <div className="flex items-center gap-2">
              {!s.favicon && <span className="text-sm text-muted-foreground">默认</span>}
              <div className="flex size-9 shrink-0 items-center justify-center rounded-md border">
                <img src={String(s.favicon || "/favicon.svg?theme")} alt="站点图标" className="size-6 object-contain" />
              </div>
              <Button size="sm" variant="outline" onClick={() => iconPicker.current?.click()}>
                <Upload /> 选择图标
              </Button>
              {s.favicon && (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => saveIcons({ favicon: "", touch_icon: "" }, "已恢复主题图标")}
                >
                  恢复主题图标
                </Button>
              )}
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
                    (icons) => saveIcons(icons, "站点图标已更新"),
                    (e: Error) => toast.error(e.message),
                  )
                }}
              />
            </div>
          </Field>
          <Field
            label="时区"
            hint={`用于计算今日流量、到期和通知。当前 ${utcOffset(hubOffset)}`}
          >
            <ZoneInput
              zones={zonesOf(s)}
              empty={`跟随系统（${String(s.timezone_system || "名称未知")}）`}
              value={String(s.timezone ?? "")}
              onChange={(v) => set("timezone", v)}
            />
            {unresolvedOf(s).includes(String(s.timezone ?? "")) && (
              <p className="text-xs text-amber-600 dark:text-amber-400">
                {String(s.timezone)} 不可用，已按系统时区计算。安装 tzdata 后恢复。
              </p>
            )}
            {offZone && (
              <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-amber-600 dark:text-amber-400">
                <span>
                  Hub 时区 {utcOffset(hubOffset)}，浏览器时区 {utcOffset(browserOffset())}
                </span>
                {here && s.timezone !== here && (
                  <Button size="xs" variant="outline" onClick={() => set("timezone", here)}>
                    改用 {here}
                  </Button>
                )}
              </p>
            )}
          </Field>
          <Field
            label="GitHub 代理"
            hint="留空直连 GitHub。"
            helpWidth="max-w-58 min-[376px]:max-w-86"
            help={<p>主题包未经签名校验，请使用可信代理。</p>}
          >
            <Input
              value={String(s.github_proxy ?? "")}
              onChange={(e) => set("github_proxy", e.target.value)}
              placeholder="https://ghfast.top"
            />
          </Field>
        </div>
        <div className="space-y-4">
          <SwitchRow
            label="开放公开状态页"
            hint="关闭后所有页面需登录"
            checked={s.public_page !== "off"}
            onChange={(v) => set("public_page", v ? "on" : "off")}
          />
          <SwitchRow
            label="信任 Cloudflare 转发的访客 IP"
            hint="仅在回源已受保护时开启。用于登录通知和限流。"
            extra={
              <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
                <span>当前访客 IP</span>
                <code className="rounded-md border bg-muted/50 px-1.5 py-0.5 font-mono text-foreground select-all">
                  {String(s.your_address ?? "未知")}
                </code>
              </p>
            }
            helpWidth="max-w-62 min-[392px]:max-w-90 min-[440px]:max-w-104"
            help={
              <>
                <p>仅在使用 Cloudflare Tunnel 或反向代理校验回源密钥时开启。仅允许 Cloudflare 回源 IP 仍有伪造访客 IP 的风险。</p>
                <p>其他 CDN 请在反向代理中配置真实 IP。</p>
              </>
            }
            checked={cdnOnly}
            onChange={(v) => set("origin_cdn_only", v ? "on" : "off")}
          />
        </div>
        <div>
          <Button
            size="sm"
            onClick={() =>
              save({
                site_name: String(s.site_name ?? ""),
                // `||` rather than `??`: an emptied box saves the default, ""
                // being the one value this key's write path refuses.
                retention_days: String(s.retention_days || "30"),
                github_proxy: String(s.github_proxy ?? ""),
                timezone: String(s.timezone ?? "").trim(),
                origin_cdn_only: s.origin_cdn_only === "on" ? "on" : "off",
                public_page: s.public_page === "off" ? "off" : "on",
              }).then((ok) => ok && onSaved())
            }
          >
            保存站点设置
          </Button>
        </div>
      </Card>
    </div>
  )
}
