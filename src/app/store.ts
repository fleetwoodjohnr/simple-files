// All window state: tabs and their panes, what each pane lists, jobs, dialogs and preferences.
import { create } from 'zustand'
import { api, errorMessage, type Config, type Hit, type IndexStatus, type Opening, type Pick, type Places, type Side, type Startup, type UpdateStatus } from '../lib/ipc'
import { ARCHIVE, BROKEN, DIR, HOME, LINK, TRASH, basename, globs, isReal, join, parent, show, type GroupKey, type Item, type Sort } from '../lib/files'

export type ViewMode = 'details' | 'list' | 'icons' | 'columns'
export interface ViewPref { view: ViewMode; sort: Sort; group: GroupKey; tile: number }

export interface Search {
  id: number
  text: string
  scope: 'below' | 'computer'
  content: boolean
  kind: string
  after: number
  minSize: number
  items: Item[]
  running: boolean
  complete: boolean
}

export interface Pane {
  id: number
  path: string
  back: string[]
  forward: string[]
  selected: Set<string>
  cursor: string | null
  anchor: string | null
  filter: string
  search: Search | null
}

export interface Tab { id: number; panes: Pane[]; active: number; sync: boolean; compare: boolean }
export interface Listing { path: string; items: Item[]; loading: boolean; error: string | null }

export interface Job {
  id: number
  label: string
  started: number
  done_bytes: number
  total_bytes: number
  done_items: number
  total_items: number
  current: string
  paused: boolean
  conflict: { from: Side; to: Side; merge: boolean; mismatch: boolean } | null
}

export type Dialog =
  | { kind: 'confirm'; title: string; message: string; action: string; danger?: boolean; run: () => unknown }
  | { kind: 'errors'; title: string; errors: [string, string][] }
  | { kind: 'properties'; paths: string[] }
  | { kind: 'batch-rename'; items: Item[] }
  | { kind: 'compress'; sources: string[]; dir: string; name: string }
  | { kind: 'open-with'; paths: string[] }
  | { kind: 'connect' }
  | { kind: 'settings' }
  | { kind: 'palette' }

export interface Settings {
  hidden: boolean
  singleClick: boolean
  preview: boolean
  sidebar: boolean
  scale: number
  favorites: string[]
  recents: string[]
  servers: string[]
  views: Record<string, ViewPref>
  view: ViewPref
}

const DEFAULTS: Settings = {
  hidden: false,
  singleClick: false,
  preview: false,
  sidebar: true,
  scale: 1,
  favorites: [],
  recents: [],
  servers: [],
  views: {},
  view: { view: 'details', sort: { key: 'name', desc: false }, group: 'none', tile: 96 },
}

const stored = <T>(key: string, fallback: T): T => {
  try {
    return { ...fallback, ...(JSON.parse(localStorage.getItem(key) ?? '{}') as object) }
  } catch {
    return fallback
  }
}

export interface State {
  info: Startup | null
  tabs: Tab[]
  tab: number
  closed: string[][]
  listings: Record<number, Listing>
  settings: Settings
  theme: 'light' | 'dark' | 'system'
  accent: string
  places: Places
  jobs: Job[]
  dialog: Dialog | null
  toast: { text: string; undo?: boolean; id: number } | null
  renaming: { pane: number; key: string } | null
  /** Shortcut to the large preview. */
  quick: boolean
  /** Which paths are cut, so they are drawn faded. */
  cut: Set<string>
  /** Items copied out of an archive, waiting to be pasted. */
  archiveClip: { archive: string; inner: string[] } | null
  drag: { paths: string[]; x: number; y: number; copy: boolean; over: string | null } | null
  index: IndexStatus
  update: UpdateStatus | null
  /** Bumped to move focus to the path bar or the search box. */
  focusPath: number
  focusSearch: number
  /** As a dialog of another program: the filter in use (-1: all files), the name to save as, and
   *  the answers to the program's own questions. */
  pickFilter: number
  pickName: string
  pickExtras: Record<string, string>
}

export const useApp = create<State>(() => ({
  info: null,
  tabs: [],
  tab: 0,
  closed: [],
  listings: {},
  settings: stored('simple-files-settings', DEFAULTS),
  theme: 'system',
  accent: 'blue',
  places: { folders: [], drives: [], network: [] },
  jobs: [],
  dialog: null,
  toast: null,
  renaming: null,
  quick: false,
  cut: new Set(),
  archiveClip: null,
  drag: null,
  index: { names: 0, building: false, enabled: true },
  update: null,
  focusPath: 0,
  focusSearch: 0,
  pickFilter: -1,
  pickName: '',
  pickExtras: {},
}))

export const get = useApp.getState
export const set = useApp.setState

export function saveSettings(change: Partial<Settings>) {
  const settings = { ...get().settings, ...change }
  set({ settings })
  localStorage.setItem('simple-files-settings', JSON.stringify(settings))
}

export const viewFor = (path: string, settings: Settings): ViewPref => settings.views[path] ?? settings.view

/** Remembered for this folder, and used for folders not set up yet. */
export function setView(path: string, change: Partial<ViewPref>) {
  const settings = get().settings
  const next = { ...viewFor(path, settings), ...change }
  const views = { ...settings.views }
  delete views[path]
  views[path] = next
  // The newest 500 folders are remembered.
  const keys = Object.keys(views)
  keys.slice(0, Math.max(0, keys.length - 500)).forEach((k) => delete views[k])
  saveSettings({ views, view: next })
}

let toasts = 0
export function toast(text: string, undo = false) {
  const id = ++toasts
  set({ toast: { text, undo, id } })
  setTimeout(() => get().toast?.id === id && set({ toast: null }), undo ? 7000 : 4500)
}

/** Runs something and shows why if it fails. */
export async function attempt<T>(work: () => Promise<T>): Promise<T | undefined> {
  try {
    return await work()
  } catch (e) {
    toast(errorMessage(e))
  }
}

// ---------- tabs and panes ----------

let ids = 1
const chosen = (select: string[]) => ({ selected: new Set(select), cursor: select[0] ?? null, anchor: select[0] ?? null })
export const newPane = (path: string, select: string[] = []): Pane => ({ id: ids++, path, back: [], forward: [], ...chosen(select), filter: '', search: null })
export const newTabValue = (path: string, select?: string[]): Tab => ({ id: ids++, panes: [newPane(path, select)], active: 0, sync: false, compare: false })

export const currentTab = (s: State = get()) => s.tabs.find((t) => t.id === s.tab)!
export const currentPane = (s: State = get()) => {
  const t = currentTab(s)
  return t.panes[t.active]
}

export function updateTab(id: number, change: (t: Tab) => Tab) {
  set((s) => ({ tabs: s.tabs.map((t) => (t.id === id ? change(t) : t)) }))
}

export function updatePane(id: number, change: Partial<Pane> | ((p: Pane) => Partial<Pane>)) {
  set((s) => ({
    tabs: s.tabs.map((t) =>
      t.panes.some((p) => p.id === id) ? { ...t, panes: t.panes.map((p) => (p.id === id ? { ...p, ...(typeof change === 'function' ? change(p) : change) } : p)) } : t,
    ),
  }))
}

export const findPane = (id: number) => get().tabs.flatMap((t) => t.panes).find((p) => p.id === id)

export function saveSession() {
  const s = get()
  if (s.info?.main) localStorage.setItem('simple-files-session', JSON.stringify(s.tabs.map((t) => t.panes[t.active].path)))
}

export function addTab(path: string, background = false, select: string[] = []) {
  // A dialog has no tabs.
  if (get().info?.pick) return navigate(currentPane().id, path)
  const tab = newTabValue(path, select)
  set((s) => {
    const at = s.tabs.findIndex((t) => t.id === s.tab) + 1
    const tabs = [...s.tabs]
    tabs.splice(background ? tabs.length : at, 0, tab)
    return { tabs, tab: background ? s.tab : tab.id }
  })
  void load(tab.panes[0].id)
  syncWatches()
}

/** Shows folders another program (or the command line) asked for, with items selected in them. */
export function showOpenings(open: Opening[]) {
  for (const { folder, select } of open.slice(0, 30)) {
    const tab = get().tabs.find((t) => t.panes[t.active].path === folder && !t.panes[t.active].search)
    if (!tab || !select.length) {
      addTab(folder, false, select)
      continue
    }
    updatePane(tab.panes[tab.active].id, { filter: '', ...chosen(select) })
    selectTab(tab.id)
  }
  const paths = open.flatMap((o) => (o.properties ? o.select : []))
  if (paths.length) set({ dialog: { kind: 'properties', paths } })
}

/** What a dialog lists: folders, and the files the program can use. */
export function wanted(pick: Pick | null | undefined, filter: number): (item: Item) => boolean {
  if (!pick) return () => true
  if (pick.mode === 'folder' || pick.mode === 'save-files') return (item) => item.dir
  const chosen = pick.filters[filter]
  if (!chosen) return () => true
  const fits = globs(chosen.globs)
  return (item) => item.dir || fits(item.name)
}

export function closeTab(id: number) {
  const { tabs, tab } = get()
  const at = tabs.findIndex((t) => t.id === id)
  if (at < 0) return
  if (tabs.length === 1) {
    void attempt(async () => (await import('@tauri-apps/api/window')).getCurrentWindow().close())
    return
  }
  const rest = tabs.filter((t) => t.id !== id)
  tabs[at].panes.forEach((p) => p.search && void api.searchStop(p.search.id))
  set((s) => ({ tabs: rest, tab: tab === id ? rest[Math.min(at, rest.length - 1)].id : tab, closed: [...s.closed, tabs[at].panes.map((p) => p.path)].slice(-20) }))
  syncWatches()
}

export function reopenTab() {
  const closed = [...get().closed]
  const paths = closed.pop()
  if (!paths) return
  set({ closed })
  addTab(paths[0])
  if (paths[1]) toggleSplit(paths[1])
}

export function selectTab(id: number) {
  set({ tab: id, renaming: null, quick: false })
  syncWatches()
  // Folders not on screen are not watched, so look again.
  currentTab().panes.forEach((p) => void load(p.id, true))
}

export function toggleSplit(path?: string) {
  const tab = currentTab()
  if (tab.panes.length > 1) {
    const keep = tab.panes[tab.active]
    updateTab(tab.id, (t) => ({ ...t, panes: [keep], active: 0, sync: false, compare: false }))
  } else {
    const other = newPane(path ?? tab.panes[0].path)
    updateTab(tab.id, (t) => ({ ...t, panes: [...t.panes, other], active: 1 }))
    void load(other.id)
  }
  syncWatches()
}

export function focusPane(paneId: number) {
  const tab = currentTab()
  const at = tab.panes.findIndex((p) => p.id === paneId)
  if (at >= 0 && at !== tab.active) {
    updateTab(tab.id, (t) => ({ ...t, active: at }))
    saveSession()
  }
}

// ---------- navigation ----------

export function navigate(paneId: number, path: string, options: { history?: boolean; select?: string; follow?: boolean } = {}) {
  const pane = findPane(paneId)
  if (!pane) return
  if (pane.search) void api.searchStop(pane.search.id)
  const same = path === pane.path
  updatePane(paneId, {
    path,
    back: options.history === false || same ? pane.back : [...pane.back, pane.path].slice(-100),
    forward: options.history === false ? pane.forward : [],
    selected: new Set(options.select ? [options.select] : []),
    cursor: options.select ?? null,
    anchor: options.select ?? null,
    filter: '',
    search: null,
  })
  set({ renaming: null })
  void load(paneId)
  syncWatches()
  saveSession()
  // Synchronised browsing: the other side makes the same step.
  const tab = get().tabs.find((t) => t.panes.some((p) => p.id === paneId))
  const other = tab?.panes.find((p) => p.id !== paneId)
  if (tab?.sync && other && options.follow !== false) {
    if (parent(path) === pane.path) {
      const next = join(other.path, basename(path))
      if (get().listings[other.id]?.items.some((i) => i.path === next && i.dir)) navigate(other.id, next, { follow: false })
    } else if (parent(pane.path) === path) navigate(other.id, parent(other.path), { follow: false })
  }
}

export function goBack(paneId: number) {
  const p = findPane(paneId)
  if (!p?.back.length) return
  const to = p.back[p.back.length - 1]
  updatePane(paneId, { back: p.back.slice(0, -1), forward: [p.path, ...p.forward] })
  navigate(paneId, to, { history: false, select: p.path })
}

export function goForward(paneId: number) {
  const p = findPane(paneId)
  if (!p?.forward.length) return
  const [to, ...rest] = p.forward
  updatePane(paneId, { back: [...p.back, p.path], forward: rest })
  navigate(paneId, to, { history: false })
}

export function goUp(paneId: number) {
  const p = findPane(paneId)
  if (!p) return
  const up = p.search ? p.path : parent(p.path)
  // Leaving an archive selects the archive itself.
  const left = p.path.endsWith(ARCHIVE) ? p.path.slice(0, -ARCHIVE.length) : p.path
  if (up !== p.path || p.search) navigate(paneId, up, { select: left })
}

// ---------- listing ----------

export const toItem = (dir: string, [name, flags, size, mtime]: [string, number, number, number]): Item => {
  const path = join(dir, name)
  return { key: path, name, path, dir: !!(flags & DIR), link: !!(flags & LINK), broken: !!(flags & BROKEN), size, mtime }
}

export const hitItem = (h: Hit): Item => ({
  key: h.path,
  name: basename(h.path),
  path: h.path,
  dir: !!(h.flags & DIR),
  link: !!(h.flags & LINK),
  broken: !!(h.flags & BROKEN),
  size: h.size,
  mtime: h.mtime,
  from: parent(h.path),
  line: h.line ?? undefined,
})

const sequence = new Map<number, number>()

async function read(path: string): Promise<Item[]> {
  if (path === HOME) return []
  if (path === TRASH) {
    return (await api.trashList()).map((t) => ({
      key: t.id, name: t.name, path: join(t.from, t.name), dir: t.dir, link: false, broken: false, size: t.dir ? 0 : t.size, mtime: t.deleted, from: t.from,
    }))
  }
  return (await api.list(path)).map((e) => toItem(path, e))
}

/** Lists the pane's folder. `quiet` keeps what is shown until the new listing arrives. */
export async function load(paneId: number, quiet = false) {
  const pane = findPane(paneId)
  if (!pane) return
  const turn = (sequence.get(paneId) ?? 0) + 1
  sequence.set(paneId, turn)
  const put = (listing: Listing) => sequence.get(paneId) === turn && set((s) => ({ listings: { ...s.listings, [paneId]: listing } }))
  const before = get().listings[paneId]
  if (!quiet || before?.path !== pane.path) put({ path: pane.path, items: [], loading: true, error: null })
  try {
    put({ path: pane.path, items: await read(pane.path), loading: false, error: null })
  } catch (e) {
    put({ path: pane.path, items: [], loading: false, error: errorMessage(e) })
  }
}

export function refreshAll() {
  currentTab().panes.forEach((p) => void load(p.id, true))
}

export function syncWatches() {
  const tab = currentTab()
  if (!tab) return
  const folders = new Set<string>()
  for (const p of tab.panes) {
    if (!isReal(p.path)) continue
    folders.add(p.path)
    // The columns view shows the folders above too.
    if (viewFor(p.path, get().settings).view === 'columns') folders.add(parent(p.path))
  }
  void api.watch([...folders])
}

export async function loadPlaces() {
  const places = await attempt(() => api.places())
  if (places) set({ places })
}

export function remember(path: string) {
  saveSettings({ recents: [path, ...get().settings.recents.filter((r) => r !== path)].slice(0, 30) })
}

/** Mounted drives and servers, for naming paths. */
export const mountRoots = (places = get().places) => [...places.drives, ...places.network]

export const title = (path: string) => (path === get().info?.home ? 'Home folder' : (mountRoots().find((r) => r.path === path && path !== '/')?.name ?? show(basename(path))))

export type { Config }
