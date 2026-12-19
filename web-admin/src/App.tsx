import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react"
import { ExternalLink, LogOut, Moon, Sun } from "lucide-react"
import { toast, Toaster } from "sonner"

import { Admin } from "@/components/Admin"
import { Login } from "@/components/Login"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import { TooltipProvider } from "@/components/ui/tooltip"
import { api, logout, provisionRefusal, useNodes } from "@/lib/api"

type Me = { authed: boolean; github: boolean; site_name: string; public_page: boolean; site: string }

// `/admin` alone is not a page. The hub redirects it to the first section; this
// applies the same alias where no such redirect ran, and drops a trailing slash
// from a section.
function normalise(p: string) {
  return p === "/admin" || p === "/admin/" ? "/admin/nodes" : p.replace(/\/$/, "") || "/admin/nodes"
}

function usePath() {
  const [path, setPath] = useState(() => {
    const start = normalise(location.pathname)
    if (start !== location.pathname) history.replaceState({}, "", start + location.search)
    return start
  })
  useEffect(() => {
    const sync = () => setPath(normalise(location.pathname))
    addEventListener("popstate", sync)
    return () => removeEventListener("popstate", sync)
  }, [])
  return [
    path,
    useCallback((next: string) => {
      const to = normalise(next)
      history.pushState({}, "", to)
      setPath(to)
    }, []),
  ] as const
}

const DARK_MEDIA = matchMedia("(prefers-color-scheme: dark)")

/**
 * The operator's own choice, or the system's while there is none. Only the toggle
 * writes the choice down: persisting the system's answer on load would pin it,
 * and the public theme served from the same origin reads this key too, so one
 * visit to the panel would leave the status page in whichever mode the system
 * happened to be in at that moment, no longer following it.
 *
 * The system's answer is subscribed to rather than copied into state: a flip
 * landing between the first render and the effect that would have attached the
 * listener is otherwise never heard, and the next one is a day away.
 */
function useTheme() {
  // Storage can be switched off for the site, and then even reading it throws.
  const [saved, setSaved] = useState(() => {
    try {
      return localStorage.getItem("theme")
    } catch {
      return null
    }
  })
  const system = useSyncExternalStore(
    (notify) => {
      DARK_MEDIA.addEventListener("change", notify)
      return () => DARK_MEDIA.removeEventListener("change", notify)
    },
    () => DARK_MEDIA.matches,
  )
  const dark = saved ? saved === "dark" : system

  // Switched with every transition held. Buttons, badges and table rows fade
  // their colours over 150 ms while everything else changes at once, leaving
  // the page in both palettes for that long.
  useEffect(() => {
    const hold = document.createElement("style")
    hold.textContent = "*,*::before,*::after{transition:none!important}"
    document.head.append(hold)
    document.documentElement.classList.toggle("dark", dark)
    // Resolves the new colours while transitions are off, so removing the
    // hold starts none.
    void document.body.offsetWidth
    hold.remove()
  }, [dark])

  return [
    dark,
    () => {
      const next = dark ? "light" : "dark"
      try {
        localStorage.setItem("theme", next)
      } catch {
        // The choice then lasts until the page is closed.
      }
      setSaved(next)
    },
  ] as const
}

export default function App() {
  const route = usePath()
  const theme = useTheme()
  const [me, setMe] = useState<Me | null>(null)
  const [meError, setMeError] = useState("")
  const identity = useRef(0)

  const loadMe = useCallback(() => {
    const request = ++identity.current
    return api<Me>("/me", { signal: AbortSignal.timeout(15_000) })
      .then((next) => {
        if (request !== identity.current) return
        setMe(next)
        setMeError("")
      })
      .catch((e: Error) => {
        if (request === identity.current) setMeError(e.message)
      })
  }, [])
  useEffect(() => {
    loadMe()
  }, [loadMe])

  // A 401 or an anonymous frame ends this view immediately, even if /me is
  // unreachable or an older /me response is still on its way.
  const revoked = useCallback(() => {
    identity.current++
    setMe((current) => current && { ...current, authed: false })
  }, [])

  if (!me) return (
    <div className="grid min-h-svh place-items-center p-6 text-sm text-muted-foreground">
      {meError ? <div className="space-y-3 text-center"><p role="alert">加载失败：{meError}</p><Button onClick={loadMe}>重试</Button></div> : "加载中…"}
    </div>
  )

  if (!me.authed) {
    const [, go] = route
    const [dark] = theme
    return (
      <>
        <Login github={me.github} onDone={() => { setMe(null); setMeError(""); loadMe(); go("/admin/nodes") }} />
        <Toaster position="top-center" theme={dark ? "dark" : "light"} />
      </>
    )
  }

  return <Panel me={me} route={route} theme={theme} loadMe={loadMe} revoked={revoked} />
}

// Mount the stream only while signed in. Unmounting also discards the previous
// session's node list and any open credential dialogs.
function Panel({ me, route: [path, go], theme: [dark, toggleTheme], loadMe, revoked }: {
  me: Me
  route: ReturnType<typeof usePath>
  theme: ReturnType<typeof useTheme>
  loadMe: () => void
  revoked: () => void
}) {
  const [signingOut, setSigningOut] = useState(false)
  const { nodes, error, refresh } = useNodes(revoked)

  async function signOut() {
    if (signingOut) return
    setSigningOut(true)
    try {
      await logout()
      location.replace("/")
    } catch (e) {
      setSigningOut(false)
      toast.error("无法确认已退出登录，请重试", { description: (e as Error).message, id: "logout", duration: Infinity })
    }
  }

  return (
    // The browser's own title tooltip waits a second or more and cannot be
    // shortened; these open after 300 ms.
    <TooltipProvider delayDuration={300}>
      <div className="min-h-svh">
        <header className="sticky top-0 z-10 border-b bg-background/80 backdrop-blur">
          <div className="mx-auto flex max-w-7xl items-center gap-3 px-4 py-3">
            {/* The site name is the way back to the status page, as in the
                theme's own header. */}
            <a href="/" className="font-semibold transition-opacity hover:opacity-70">
              {me.site_name || "Monitor"}
            </a>
            <span className="text-xs text-muted-foreground">后台</span>
            <div className="flex-1" />
            {/* The status page is a separate app, so this is a navigation. */}
            <Button variant="ghost" size="sm" asChild>
              <a href="/">
                <ExternalLink /> 状态面板
              </a>
            </Button>
            <Button variant="ghost" size="icon" onClick={toggleTheme} title="切换主题">
              {dark ? <Sun /> : <Moon />}
            </Button>
            <Button variant="ghost" size="icon" disabled={signingOut} onClick={signOut} title="退出登录">
              <LogOut />
            </Button>
          </div>
        </header>

        <main className="mx-auto max-w-7xl space-y-5 px-4 py-6">
          {error && <p className="text-sm text-destructive">{error}</p>}
          {!nodes ? (
            <Skeleton className="h-64" />
          ) : (
            <Admin
              path={path}
              go={go}
              nodes={nodes}
              refresh={refresh}
              // The hub's own public URL rather than this browser's address: the
              // panel is frequently reached over a loopback port behind a proxy,
              // while the install command and OAuth callback need the real one.
              site={me.site || location.origin}
              // Why this page cannot add nodes, measured by the rule the hub applies
              // to the `Origin` it receives; empty when it can.
              refusal={provisionRefusal(location.origin, me.site)}
              reloadMe={loadMe}
            />
          )}
        </main>

        <Toaster position="top-center" theme={dark ? "dark" : "light"} />
      </div>
    </TooltipProvider>
  )
}
