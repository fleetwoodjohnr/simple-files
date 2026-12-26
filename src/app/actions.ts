// What the buttons, menus and keys do.
import { api, errorMessage, isCmdError, type Request } from '../lib/ipc'
import { ARCHIVE, HOME, TRASH, basename, inArchive, isArchive, isReal, join, parent, show, sortItems, type Item } from '../lib/files'
import { define, forget } from './commands'
import {
  addTab, attempt, closeTab, currentPane, currentTab, findPane, focusPane, get, goBack, goForward, goUp, load, navigate,
  refreshAll, remember, reopenTab, saveSettings, selectTab, set, setView, syncWatches, toast, toggleSplit, updatePane, updateTab,
  viewFor, wanted, type Job, type ViewMode,
} from './store'

export const listingFor = (paneId: number) => {
  const pane = findPane(paneId)
  if (!pane) return []
  return pane.search ? pane.search.items : (get().listings[paneId]?.items ?? [])
}

export const selection = (pane = currentPane()): Item[] => listingFor(pane.id).filter((i) => pane.selected.has(i.key))

/** The folder new things go into, if the pane shows a real one. */
const folder = (pane = currentPane()) => (isReal(pane.path) && !pane.search ? pane.path : null)

const count = (n: number, noun = 'item') => `${n} ${noun}${n === 1 ? '' : 's'}`
const names = (items: Item[]) => (items.length === 1 ? `“${show(items[0].name)}”` : count(items.length))

// ---------- jobs ----------

const patch = (id: number, change: Partial<Job>) => set((s) => ({ jobs: s.jobs.map((j) => (j.id === id ? { ...j, ...change } : j)) }))

/** Starts a long operation and follows it. Resolves when it is over. */
export async function startJob(request: Request, label: string, done?: string, undoable = true): Promise<boolean> {
  return new Promise((resolve) => {
    let id = 0
    let finished = false
    // Events can arrive before the call that returns the id does.
    const waiting: (() => void)[] = []
    const after = (f: () => void) => (id ? f() : waiting.push(f))
    api
      .opStart(request, (event) =>
        after(() => {
          if (event.type === 'progress') {
            const { type: _, ...progress } = event
            patch(id, progress)
          } else if (event.type === 'conflict') {
            patch(id, { conflict: event })
          } else {
            finished = true
            set((s) => ({ jobs: s.jobs.filter((j) => j.id !== id) }))
            refreshAll()
            const pane = currentPane()
            if (folder(pane)) {
              const made = event.created.filter((p) => parent(p) === pane.path)
              if (made.length) updatePane(pane.id, { selected: new Set(made), cursor: made[0], anchor: made[0] })
            }
            if (event.errors.length) set({ dialog: { kind: 'errors', title: `${label}: not everything worked`, errors: event.errors } })
            else if (done && !event.cancelled) toast(event.skipped ? `${done} (${count(event.skipped)} skipped)` : done, undoable)
            resolve(!event.errors.length && !event.cancelled)
          }
        }),
      )
      .then((started) => {
        id = started
        if (!finished) {
          set((s) => ({
            jobs: [...s.jobs, { id, label, started: Date.now(), done_bytes: 0, total_bytes: 0, done_items: 0, total_items: 0, current: '', paused: false, conflict: null }],
          }))
        }
        waiting.splice(0).forEach((f) => f())
      })
      .catch((e) => {
        toast(errorMessage(e))
        resolve(false)
      })
  })
}

export function transfer(kind: 'copy' | 'move', sources: string[], dest: string) {
  if (!sources.length) return
  const what = count(sources.length)
  return startJob(
    { kind, sources, dest },
    `${kind === 'copy' ? 'Copying' : 'Moving'} ${what} to ${show(basename(dest))}`,
    `${kind === 'copy' ? 'Copied' : 'Moved'} ${what}`,
  )
}

export function extract(archive: string, inner: string[], dest: string) {
  return startJob({ kind: 'extract', archive, sources: inner, dest }, `Extracting ${show(basename(archive))}`, `Extracted to ${show(basename(dest))}`)
}

// ---------- clipboard ----------

const innerOf = (path: string) => path.slice(path.indexOf(ARCHIVE) + ARCHIVE.length)
export const archiveOf = (path: string) => path.slice(0, path.indexOf(ARCHIVE))

export async function copy(cut: boolean) {
  const items = selection()
  if (!items.length || currentPane().path === TRASH) return
  if (inArchive(items[0].path)) {
    if (cut) return toast('Archives are read-only: copy from them instead')
    await attempt(() => api.clipboardWrite([], false))
    set({ archiveClip: { archive: archiveOf(items[0].path), inner: items.map((i) => innerOf(i.path)) }, cut: new Set() })
  } else {
    const paths = items.map((i) => i.path)
    await attempt(() => api.clipboardWrite(paths, cut))
    set({ archiveClip: null, cut: new Set(cut ? paths : []) })
  }
  toast(`${cut ? 'Cut' : 'Copied'} ${names(items)}`)
}

export async function paste(into = folder()) {
  if (!into) return toast('Things cannot be pasted here')
  const clip = await attempt(() => api.clipboardRead())
  if (clip) {
    set({ archiveClip: null })
    await transfer(clip.cut ? 'move' : 'copy', clip.paths, into)
    // Cut files have moved: pasting them again would fail.
    if (clip.cut) {
      set({ cut: new Set() })
      await attempt(() => api.clipboardWrite([], false))
    }
    return
  }
  const archived = get().archiveClip
  if (archived) await extract(archived.archive, archived.inner, into)
}

// ---------- file actions ----------

export async function open(item: Item, pane = currentPane(), inNewTab = false) {
  if (pane.path === TRASH) return set({ dialog: { kind: 'confirm', title: 'In the trash', message: `Restore “${show(item.name)}” to use it.`, action: 'Restore', run: () => restore([item]) } })
  // For another program an archive is a file like any other.
  if (get().info!.pick && !item.dir) return accept(item)
  // Archives open like folders.
  const target = item.dir ? item.path : isArchive(item.name) && !inArchive(item.path) ? item.path + ARCHIVE : null
  if (target) return inNewTab ? addTab(target, true) : navigate(pane.id, target)
  try {
    await api.open(item.path)
    remember(item.path)
  } catch (e) {
    if (isCmdError(e) && e.code === 'confirm-run') {
      set({ dialog: { kind: 'confirm', title: 'Run this program?', message: `“${show(item.name)}” is a program. Run it only if you know where it came from.`, action: 'Run', danger: true, run: () => attempt(() => api.open(item.path, true)) } })
    } else toast(errorMessage(e))
  }
}

// ---------- as a dialog of another program ----------

const PICKED = 'simple-files-picked'
/** Where the last file was chosen, for programs that suggest no folder. */
export const lastPicked = () => localStorage.getItem(PICKED)

export const cancelPick = () => attempt(() => api.pickAnswer(null))

/** Gives the program `item`, or what is selected or typed. The window closes if that is accepted. */
export async function accept(item?: Item, replace = false): Promise<void> {
  const pick = get().info!.pick!
  const pane = currentPane()
  // In the order they are shown: a program may take them one by one.
  const items = item ? [item] : sortItems(selection(pane), viewFor(pane.path, get().settings).sort)
  const here = folder(pane)
  let paths: string[]
  if (pick.mode === 'save' && !item) {
    const name = get().pickName
    if (!here) return toast('Open the folder to save in first')
    if (!name) return
    if (name.includes('/')) return toast('A name can’t contain “/”')
    const path = join(here, name)
    if (listingFor(pane.id).some((i) => i.path === path && i.dir)) return navigate(pane.id, path)
    paths = [path]
  } else if (pick.mode === 'folder' || pick.mode === 'save-files') {
    const folders = items.filter((i) => i.dir)
    paths = folders.length ? folders.map((i) => i.path) : here ? [here] : []
  } else {
    if (items.length === 1 && items[0].dir) return navigate(pane.id, items[0].path)
    paths = items.filter((i) => !i.dir).map((i) => i.path)
  }
  if (!paths.length) return
  if (pane.path === TRASH || !paths.every(isReal)) return toast('Restore or extract it first')
  const { pickFilter, pickExtras } = get()
  localStorage.setItem(PICKED, pick.mode === 'folder' ? paths[0] : parent(paths[0]))
  try {
    await api.pickAnswer({ paths, filter: pickFilter < 0 ? null : pickFilter, extras: pickExtras, replace })
  } catch (e) {
    if (isCmdError(e) && e.code === 'exists') {
      set({ dialog: { kind: 'confirm', title: 'Replace this file?', message: `“${show(basename(paths[0]))}” is already there. Saving replaces what is in it.`, action: 'Replace', danger: true, run: () => accept(item, true) } })
    } else toast(errorMessage(e))
  }
}

export async function trash(items = selection()) {
  const pane = currentPane()
  if (!items.length) return
  if (pane.path === TRASH) return removeForever(items)
  if (inArchive(items[0].path)) return toast('Archives are read-only')
  // Servers keep no trash: ask before deleting outright.
  if (get().places.network.some((n) => n.path && items[0].path.startsWith(`${n.path}/`))) return removeForever(items)
  await startJob({ kind: 'trash', sources: items.map((i) => i.path) }, `Trashing ${names(items)}`, `Moved ${names(items)} to the trash`)
}

export function removeForever(items = selection()) {
  if (!items.length || inArchive(items[0].path)) return
  const inTrash = currentPane().path === TRASH
  set({
    dialog: {
      kind: 'confirm',
      title: 'Delete for good?',
      message: `${names(items)} will be deleted. This cannot be undone.`,
      action: 'Delete',
      danger: true,
      run: async () => {
        if (inTrash) {
          await attempt(() => api.trashPurge(items.map((i) => i.key)))
          refreshAll()
        } else await startJob({ kind: 'delete', sources: items.map((i) => i.path) }, `Deleting ${names(items)}`, `Deleted ${names(items)}`, false)
      },
    },
  })
}

export async function restore(items = selection()) {
  await attempt(() => api.trashRestore(items.map((i) => i.key)))
  refreshAll()
}

export function emptyTrash() {
  set({
    dialog: {
      kind: 'confirm', title: 'Empty the trash?', message: 'Everything in the trash is deleted for good.', action: 'Empty trash', danger: true,
      run: async () => {
        await attempt(() => api.trashPurge(null))
        refreshAll()
      },
    },
  })
}

export function rename(items = selection()) {
  const pane = currentPane()
  if (!items.length || !folder(pane) && !pane.search) return
  if (inArchive(items[0].path)) return toast('Archives are read-only')
  if (items.length === 1) set({ renaming: { pane: pane.id, key: items[0].key } })
  else set({ dialog: { kind: 'batch-rename', items } })
}

export async function applyRename(pairs: [string, string][]) {
  set({ renaming: null })
  if (!pairs.length) return
  const pane = currentPane()
  try {
    await api.rename(pairs)
    const to = join(parent(pairs[0][0]), pairs[0][1])
    updatePane(pane.id, { selected: new Set([to]), cursor: to, anchor: to })
  } catch (e) {
    toast(errorMessage(e))
  }
  void load(pane.id, true)
}

/** Creates with a free name, then lets the person type over it. */
export async function createNew(isFolder: boolean) {
  const pane = currentPane()
  const dir = folder(pane)
  if (!dir) return toast('Nothing can be created here')
  const taken = new Set(listingFor(pane.id).map((i) => i.name))
  const base = isFolder ? 'New folder' : 'New file'
  let name = base
  for (let n = 2; taken.has(name); n++) name = `${base} (${n})`
  const path = await attempt(() => api.create(dir, name, isFolder))
  if (!path) return
  updatePane(pane.id, { filter: '', selected: new Set([path]), cursor: path, anchor: path })
  await load(pane.id, true)
  set({ renaming: { pane: pane.id, key: path } })
}

/** Moves the selection into a new folder beside it. */
export async function newFolderWith(items = selection()) {
  const dir = folder()
  if (!dir || !items.length) return
  const taken = new Set(listingFor(currentPane().id).map((i) => i.name))
  let name = 'New folder'
  for (let n = 2; taken.has(name); n++) name = `New folder (${n})`
  const path = await attempt(() => api.create(dir, name, true))
  if (!path) return
  await transfer('move', items.map((i) => i.path), path)
  set({ renaming: { pane: currentPane().id, key: path } })
}

export function pin(path: string) {
  const { favorites } = get().settings
  if (!favorites.includes(path)) saveSettings({ favorites: [...favorites, path] })
}
export const unpin = (path: string) => saveSettings({ favorites: get().settings.favorites.filter((f) => f !== path) })

export async function undo(redo = false) {
  try {
    await (redo ? api.redo() : api.undo())
    toast(redo ? 'Redone' : 'Undone')
  } catch (e) {
    toast(errorMessage(e))
  }
  refreshAll()
}

export function extractHere(item: Item) {
  return extract(item.path, [], parent(item.path))
}

export function compress(items = selection()) {
  const dir = folder()
  if (!dir || !items.length) return
  const name = items.length === 1 ? items[0].name : basename(dir)
  set({ dialog: { kind: 'compress', sources: items.map((i) => i.path), dir, name: name === '/' ? 'Archive' : name } })
}

export function toOtherPane(kind: 'copy' | 'move') {
  const tab = currentTab()
  const other = tab.panes[1 - tab.active]
  const items = selection()
  if (!other || !items.length || !folder(other)) return toast('Open a folder in the other pane first')
  if (inArchive(items[0].path)) return void extract(archiveOf(items[0].path), items.map((i) => innerOf(i.path)), other.path)
  void transfer(kind, items.map((i) => i.path), other.path)
}

// ---------- commands ----------

const stepTab = (by: number) => {
  const { tabs, tab } = get()
  const at = tabs.findIndex((t) => t.id === tab)
  selectTab(tabs[(at + by + tabs.length) % tabs.length].id)
}

const view = (mode: ViewMode) => () => {
  setView(currentPane().path, { view: mode })
  syncWatches()
}
const TILES = [64, 96, 144, 208]
const zoom = (by: number) => () => {
  const path = currentPane().path
  const now = viewFor(path, get().settings)
  const at = TILES.indexOf(now.tile)
  const tile = by === 0 ? 96 : TILES[Math.max(0, Math.min(TILES.length - 1, (at < 0 ? 1 : at) + by))]
  setView(path, { tile, view: 'icons' })
}

const hasSelection = () => currentPane().selected.size > 0
const split = () => currentTab().panes.length > 1
const oneDir = () => {
  const s = selection()
  return s.length === 1 && s[0].dir ? s[0] : null
}

export function defineCommands() {
  define(
    { id: 'new-tab', label: 'New tab', keys: 'Mod-t', global: true, run: () => addTab(isReal(currentPane().path) ? currentPane().path : HOME) },
    { id: 'close-tab', label: 'Close tab', keys: 'Mod-w', alt: 'Mod-F4', global: true, run: () => closeTab(get().tab) },
    { id: 'reopen-tab', label: 'Reopen closed tab', keys: 'Mod-Shift-t', global: true, run: reopenTab },
    { id: 'next-tab', label: 'Next tab', keys: 'Mod-Tab', alt: 'Mod-PageDown', global: true, run: () => stepTab(1) },
    { id: 'prev-tab', label: 'Previous tab', keys: 'Mod-Shift-Tab', alt: 'Mod-PageUp', global: true, run: () => stepTab(-1) },
    ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => ({
      id: `tab-${n}`, label: n === 9 ? 'Last tab' : `Tab ${n}`, keys: `Mod-${n}`, global: true,
      run: () => {
        const tabs = get().tabs
        const t = n === 9 ? tabs[tabs.length - 1] : tabs[n - 1]
        if (t) selectTab(t.id)
      },
    })),
    { id: 'new-window', label: 'New window', keys: 'Mod-n', global: true, run: () => attempt(() => api.newWindow([currentPane().path])) },

    { id: 'back', label: 'Back', keys: 'Alt-ArrowLeft', global: true, run: () => goBack(currentPane().id) },
    { id: 'forward', label: 'Forward', keys: 'Alt-ArrowRight', global: true, run: () => goForward(currentPane().id) },
    { id: 'up', label: 'Up one folder', keys: 'Alt-ArrowUp', global: true, run: () => goUp(currentPane().id) },
    { id: 'home', label: 'Go to Home', keys: 'Alt-Home', global: true, run: () => navigate(currentPane().id, HOME) },
    { id: 'trash-open', label: 'Go to Trash', run: () => navigate(currentPane().id, TRASH) },
    { id: 'refresh', label: 'Refresh', keys: 'F5', alt: 'Mod-r', global: true, run: refreshAll },
    { id: 'path-bar', label: 'Type a location', keys: 'Mod-l', alt: 'Alt-d', global: true, run: () => set((s) => ({ focusPath: s.focusPath + 1 })) },
    { id: 'filter', label: 'Search', keys: 'Mod-f', alt: 'Mod-k', global: true, run: () => set((s) => ({ focusSearch: s.focusSearch + 1 })) },

    { id: 'open', label: 'Open', when: hasSelection, run: () => (get().info!.pick ? accept() : selection().slice(0, 10).forEach((i, n) => void open(i, currentPane(), n > 0))) },
    { id: 'open-new-tab', label: 'Open in new tab', keys: 'Mod-Enter', when: () => !!oneDir(), run: () => addTab(oneDir()!.path, true) },
    { id: 'open-with', label: 'Open with…', when: () => hasSelection() && selection().every((i) => isReal(i.path) && !i.dir), run: () => set({ dialog: { kind: 'open-with', paths: selection().map((i) => i.path) } }) },
    { id: 'rename', label: 'Rename', keys: 'F2', when: hasSelection, run: () => rename() },
    { id: 'trash', label: 'Move to trash', keys: 'Delete', alt: 'Mod-d', when: hasSelection, run: () => trash() },
    { id: 'delete', label: 'Delete for good', keys: 'Shift-Delete', when: hasSelection, run: () => removeForever() },
    { id: 'copy', label: 'Copy', keys: 'Mod-c', when: hasSelection, run: () => copy(false) },
    { id: 'cut', label: 'Cut', keys: 'Mod-x', when: hasSelection, run: () => copy(true) },
    { id: 'paste', label: 'Paste', keys: 'Mod-v', run: () => paste() },
    {
      id: 'copy-path', label: 'Copy path', keys: 'Mod-Shift-c', run: async () => {
        const paths = selection().map((i) => i.path)
        const text = (paths.length ? paths : [currentPane().path]).map(show).join('\n')
        await navigator.clipboard.writeText(text)
        toast('Path copied')
      },
    },
    { id: 'new-folder', label: 'New folder', keys: 'Mod-Shift-n', run: () => createNew(true) },
    { id: 'new-file', label: 'New file', run: () => createNew(false) },
    { id: 'folder-from-selection', label: 'Move to new folder', when: hasSelection, run: () => newFolderWith() },
    { id: 'link', label: 'Make link here', when: hasSelection, run: async () => { const dir = folder(); if (dir) { await attempt(() => api.link(selection().map((i) => i.path), dir)); refreshAll() } } },
    { id: 'compress', label: 'Compress…', when: () => hasSelection() && !!folder(), run: () => compress() },
    { id: 'undo', label: 'Undo', keys: 'Mod-z', run: () => undo() },
    { id: 'redo', label: 'Redo', keys: 'Mod-y', alt: 'Mod-Shift-z', run: () => undo(true) },
    {
      id: 'select-all', label: 'Select all', keys: 'Mod-a', run: () => {
        const pane = currentPane()
        const { hidden } = get().settings
        const fits = wanted(get().info!.pick, get().pickFilter)
        updatePane(pane.id, { selected: new Set(listingFor(pane.id).filter((i) => fits(i) && (hidden || !i.name.startsWith('.')) && i.name.toLowerCase().includes(pane.filter.toLowerCase())).map((i) => i.key)) })
      },
    },
    { id: 'properties', label: 'Properties', keys: 'Alt-Enter', run: () => {
      const items = selection().map((i) => i.path)
      const paths = items.length ? items : [currentPane().path]
      if (paths.every(isReal) && currentPane().path !== TRASH) set({ dialog: { kind: 'properties', paths } })
    } },

    { id: 'hidden', label: 'Show or hide hidden files', keys: 'Mod-h', run: () => saveSettings({ hidden: !get().settings.hidden }) },
    { id: 'view-details', label: 'Details view', keys: 'Mod-Shift-6', run: view('details') },
    { id: 'view-list', label: 'List view', keys: 'Mod-Shift-5', run: view('list') },
    { id: 'view-icons', label: 'Icons view', keys: 'Mod-Shift-2', run: view('icons') },
    { id: 'view-columns', label: 'Columns view', keys: 'Mod-Shift-7', run: view('columns') },
    { id: 'zoom-in', label: 'Bigger icons', keys: 'Mod-=', alt: 'Mod-Shift-+', run: zoom(1) },
    { id: 'zoom-out', label: 'Smaller icons', keys: 'Mod--', run: zoom(-1) },
    { id: 'zoom-reset', label: 'Normal icons', keys: 'Mod-0', run: zoom(0) },

    { id: 'split', label: 'Split view', keys: 'F3', alt: 'Mod-\\', global: true, run: () => toggleSplit() },
    { id: 'other-pane', label: 'Switch pane', keys: 'F6', global: true, when: split, run: () => focusPane(currentTab().panes[1 - currentTab().active].id) },
    { id: 'copy-other', label: 'Copy to other pane', keys: 'Alt-c', when: split, run: () => toOtherPane('copy') },
    { id: 'move-other', label: 'Move to other pane', keys: 'Alt-m', when: split, run: () => toOtherPane('move') },
    { id: 'sync', label: 'Synchronised browsing', keys: 'Mod-Shift-s', when: split, run: () => updateTab(get().tab, (t) => ({ ...t, sync: !t.sync })) },
    { id: 'compare', label: 'Compare folders', keys: 'Mod-Shift-d', when: split, run: () => updateTab(get().tab, (t) => ({ ...t, compare: !t.compare })) },

    { id: 'preview', label: 'Preview pane', keys: 'Alt-p', run: () => saveSettings({ preview: !get().settings.preview }) },
    { id: 'quick-look', label: 'Quick look', run: () => set({ quick: !get().quick }) },
    { id: 'sidebar', label: 'Sidebar', keys: 'Mod-b', run: () => saveSettings({ sidebar: !get().settings.sidebar }) },
    { id: 'connect', label: 'Connect to server…', run: () => set({ dialog: { kind: 'connect' } }) },
    { id: 'palette', label: 'Command palette', keys: 'Mod-Shift-p', global: true, run: () => set({ dialog: { kind: 'palette' } }) },
    { id: 'settings', label: 'Settings', keys: 'Mod-,', global: true, run: () => set({ dialog: { kind: 'settings' } }) },
  )
}

/** A dialog shows one folder, and Escape cancels it. */
export function definePickCommands() {
  forget('new-tab', 'reopen-tab', 'open-new-tab', 'new-window', 'split', 'settings')
  define({ id: 'pick-cancel', label: 'Cancel', keys: 'Escape', run: cancelPick })
}
