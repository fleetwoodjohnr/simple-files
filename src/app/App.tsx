import { useEffect, useMemo, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { api, errorMessage, type IndexStatus, type Opening } from '../lib/ipc'
import { HOME, TRASH, crumbs, isReal, parent, show, size } from '../lib/files'
import { CtxContent, CtxMenu, CtxTrigger, TooltipProvider, cx } from '../ui'
import { defineCommands, definePickCommands, lastPicked, selection } from './actions'
import { handleKeydown } from './commands'
import { Dialogs } from './Dialogs'
import { drop, dropTarget } from './drag'
import { Jobs } from './Jobs'
import { PickBar, PickHeader, pickTitle } from './PickBar'
import { PreviewPane, QuickLook } from './Preview'
import { Sidebar } from './Sidebar'
import {
  currentPane, focusPane, get, load, loadPlaces, mountRoots, navigate, newTabValue, saveSession, set, showOpenings, syncWatches, title, useApp, viewFor, type Pane,
} from './store'
import { TabBar } from './TabBar'
import { startTheme } from './theme'
import { Toolbar } from './Toolbar'
import { startUpdate } from './update'
import { Browser, useVisible } from './views/Browser'
import { ColumnsView } from './views/Columns'
import { HomeView } from './views/Home'
import { PaneMenu } from './views/Menu'

async function start() {
  startTheme()
  defineCommands()
  const info = await api.startup()
  const { pick } = info
  let paths: string[] = []
  if (!info.open.length && info.main) {
    try {
      paths = JSON.parse(localStorage.getItem('simple-files-session') ?? '[]') as string[]
    } catch {
      paths = []
    }
  }
  if (!paths.length) paths = [pick ? (lastPicked() ?? info.home) : HOME]
  const tabs = info.open.length ? info.open.slice(0, 30).map((o) => newTabValue(o.folder, o.select)) : paths.slice(0, 30).map((p) => newTabValue(p))
  if (pick) {
    definePickCommands()
    set({ pickFilter: pick.filters.length ? pick.filter : -1, pickName: pick.name })
  }
  set({ info, tabs, tab: tabs[tabs.length - 1].id })
  const properties = info.open.flatMap((o) => (o.properties ? o.select : []))
  if (properties.length) set({ dialog: { kind: 'properties', paths: properties } })
  await Promise.all(tabs.map((t) => load(t.panes[0].id)))
  syncWatches()
  void loadPlaces()
  void api.indexStatus().then((index) => set({ index }))
  if (pick) return
  // Well after the window is up.
  setTimeout(() => void startUpdate(true), 5000)
  setInterval(() => void startUpdate(true), 3_600_000)
}

function listeners() {
  const here = getCurrentWebviewWindow()
  const off = [
    listen<string[]>('changed', ({ payload }) => {
      const changed = new Set(payload)
      for (const tab of get().tabs) {
        if (tab.id !== get().tab) continue
        for (const pane of tab.panes) {
          const columns = viewFor(pane.path, get().settings).view === 'columns'
          if (changed.has(pane.path) || (columns && payload.some((p) => pane.path.startsWith(p)))) void load(pane.id, true)
        }
      }
    }),
    listen('places', () => void loadPlaces()),
    listen<IndexStatus>('index', ({ payload }) => set({ index: payload })),
    here.listen<Opening[]>('open', ({ payload }) => showOpenings(payload)),
    here.listen<[string[], number, number]>('dropped', ({ payload: [paths, x, y] }) => {
      // On a dialog it means "this one".
      if (get().info?.pick) return paths.length ? navigate(currentPane().id, parent(paths[0]), { select: paths[0] }) : undefined
      const target = dropTarget(x / devicePixelRatio, y / devicePixelRatio) ?? currentPane().path
      // From another application: always a copy, so nothing is taken away from it. What is
      // already there (our own files, dragged out and back) is left alone.
      drop(paths.filter((p) => parent(p) !== target), target, target !== TRASH)
    }),
    here.listen('close-blocked', () => {
      set({ dialog: { kind: 'confirm', title: 'Files are still being copied', message: 'Quitting now stops them part way.', action: 'Quit anyway', danger: true, run: () => api.quit() } })
    }),
  ]
  return () => off.forEach((p) => void p.then((f) => f()))
}

function PaneArea({ pane, split, active }: { pane: Pane; split: boolean; active: boolean }) {
  const view = useApp((s) => viewFor(pane.path, s.settings).view)
  const home = pane.path === HOME && !pane.search
  const homeDir = useApp((s) => s.info!.home)
  const places = useApp((s) => s.places)
  const content = home ? <HomeView pane={pane} /> : view === 'columns' && pane.path !== TRASH ? <ColumnsView pane={pane} active={active} /> : <Browser pane={pane} active={active} />
  return (
    <section
      aria-label={title(pane.path)}
      data-pane-active={active || undefined}
      data-drop={isReal(pane.path) ? pane.path : undefined}
      onPointerDownCapture={() => focusPane(pane.id)}
      className={cx('flex min-w-0 flex-1 flex-col bg-panel', split && 'border-r border-border last:border-r-0')}
    >
      {split && (
        <div className={cx('truncate border-b-2 px-3 py-1 text-[12px]', active ? 'border-accent text-accent-ink' : 'border-border text-text-3')} title={show(pane.path)}>
          {crumbs(pane.path, homeDir, mountRoots(places)).map((c) => c.label).join(' › ')}
        </div>
      )}
      <div className="min-h-0 flex-1">
        {home ? (
          content
        ) : (
          <CtxMenu>
            <CtxTrigger asChild>
              <div className="h-full">{content}</div>
            </CtxTrigger>
            <CtxContent>
              <PaneMenu pane={pane} />
            </CtxContent>
          </CtxMenu>
        )}
      </div>
    </section>
  )
}

function StatusBar({ pane }: { pane: Pane }) {
  const { items, listing } = useVisible(pane)
  const [free, setFree] = useState<number | null>(null)
  useEffect(() => {
    if (!isReal(pane.path)) return setFree(null)
    let current = true
    // Some servers report no size at all; then nothing is said.
    api.space(pane.path).then((s) => current && setFree(s.total ? s.free : null), () => current && setFree(null))
    return () => {
      current = false
    }
  }, [pane.path, listing])
  const total = useMemo(() => (pane.selected.size ? selection(pane).reduce((n, i) => n + i.size, 0) : 0), [pane, listing])
  const count = `${items.length.toLocaleString()} item${items.length === 1 ? '' : 's'}`
  return (
    <footer className="flex h-6 shrink-0 items-center gap-4 border-t border-border bg-panel-2 px-3 text-[11.5px] text-text-3">
      {pane.path !== HOME && <span>{listing?.loading || pane.search?.running ? `${pane.search ? 'Searching' : 'Loading'}… ${count}` : count}</span>}
      {pane.selected.size > 0 && <span>{pane.selected.size.toLocaleString()} selected{total > 0 ? ` (${size(total)})` : ''}</span>}
      {pane.search && !pane.search.running && !pane.search.complete && <span>Stopped at the first 5,000 results</span>}
      <span className="ml-auto">{free !== null && `${size(free)} free`}</span>
    </footer>
  )
}

function Window() {
  const tab = useApp((s) => s.tabs.find((t) => t.id === s.tab)!)
  const settings = useApp((s) => s.settings)
  const pane = tab.panes[tab.active]
  const pick = useApp((s) => s.info!.pick)

  useEffect(() => {
    document.title = pick ? pickTitle(pick) : `${title(pane.path)} – Simple Files`
    saveSession()
  }, [pane.path, tab.id])
  useEffect(() => {
    document.documentElement.style.setProperty('--ui-scale', String(settings.scale))
  }, [settings.scale])

  return (
    <div className="flex h-full flex-col overflow-hidden bg-bg">
      {pick ? <PickHeader pick={pick} /> : <TabBar />}
      <Toolbar />
      <div className="flex min-h-0 flex-1">
        {settings.sidebar && <Sidebar />}
        <main className="flex min-w-0 flex-1">
          {tab.panes.map((p, i) => (
            <PaneArea key={p.id} pane={p} split={tab.panes.length > 1} active={i === tab.active} />
          ))}
        </main>
        {settings.preview && <PreviewPane />}
      </div>
      {pick ? <PickBar pick={pick} pane={pane} /> : <StatusBar pane={pane} />}
    </div>
  )
}

export function App() {
  const ready = useApp((s) => !!s.info && s.tabs.length > 0)
  const [error, setError] = useState('')
  useEffect(() => {
    const off = listeners()
    // The webview's own menu (Reload, Inspect) never appears; ours do.
    const menu = (e: MouseEvent) => !(e.target as HTMLElement).closest('input, textarea') && e.preventDefault()
    window.addEventListener('keydown', handleKeydown)
    window.addEventListener('contextmenu', menu)
    return () => {
      off()
      window.removeEventListener('keydown', handleKeydown)
      window.removeEventListener('contextmenu', menu)
    }
  }, [])
  useEffect(() => {
    if (!get().info) start().catch((e) => setError(errorMessage(e)))
  }, [])
  if (error) return <p role="alert" className="p-8">{error}</p>
  if (!ready) return null
  return (
    <TooltipProvider>
      <Window />
      <Dialogs />
      <QuickLook />
      <Jobs />
    </TooltipProvider>
  )
}
