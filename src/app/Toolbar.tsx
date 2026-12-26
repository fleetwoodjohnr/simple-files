// Navigation, the address bar, search and the command bar.
import { useEffect, useRef, useState } from 'react'
import {
  ArrowDownUp, ArrowLeft, ArrowRight, ArrowUp, ChevronRight, ClipboardPaste, Columns2, Columns3, Copy, Eye, FilePlus, FolderPlus,
  LayoutGrid, LayoutList, List, MoreHorizontal, PanelRight, Pencil, Plus, RotateCw, Scissors, Search, Trash2, X,
} from 'lucide-react'
import { api } from '../lib/ipc'
import { ARCHIVE, HOME, TRASH, crumbs, inArchive, isReal, show, type GroupKey, type SortKey } from '../lib/files'
import { IconBtn, Menu, MenuCheck, MenuContent, MenuItem, MenuLabel, MenuSep, MenuTrigger, Segmented, cx, inputCls } from '../ui'
import { emptyTrash, paste } from './actions'
import { available, command, runCommand } from './commands'
import { runSearch, stopSearch } from './search'
import { currentPane, goBack, goForward, mountRoots, navigate, setView, syncWatches, toast, updatePane, useApp, viewFor, type Pane, type ViewMode } from './store'

function AddressBar({ pane }: { pane: Pane }) {
  const home = useApp((s) => s.info!.home)
  const places = useApp((s) => s.places)
  const focus = useApp((s) => s.focusPath)
  const [editing, setEditing] = useState(false)
  const bar = useRef<HTMLElement>(null)
  const first = useRef(focus)

  useEffect(() => {
    if (focus !== first.current) setEditing(true)
    first.current = focus
  }, [focus])
  useEffect(() => setEditing(false), [pane.path, pane.id])
  useEffect(() => {
    // The deepest folders stay visible.
    bar.current?.scrollTo({ left: bar.current.scrollWidth })
  }, [pane.path, editing])

  const go = (text: string) => {
    let path = text.trim()
    if (!path) return setEditing(false)
    if (/^(smb|sftp|ftps?|davs?):\/\//i.test(path)) {
      setEditing(false)
      toast('Connecting…')
      void api.connect(path).then((p) => navigate(pane.id, p), (e) => toast(e.message ?? String(e)))
      return
    }
    if (path === 'trash:' || path.toLowerCase() === 'trash') path = TRASH
    else if (path.toLowerCase() === 'home') path = HOME
    else {
      if (path === '~' || path.startsWith('~/')) path = home + path.slice(1)
      if (!path.startsWith('/')) path = `${isReal(pane.path) ? pane.path : home}/${path}`
      // Resolves "." and "..".
      const parts: string[] = []
      for (const part of path.split('/')) {
        if (part === '..') parts.pop()
        else if (part && part !== '.') parts.push(part)
      }
      path = `/${parts.join('/')}`
    }
    setEditing(false)
    navigate(pane.id, path)
  }

  if (editing) {
    return (
      <input
        aria-label="Location"
        autoFocus
        spellCheck={false}
        defaultValue={isReal(pane.path) ? show(pane.path) : ''}
        placeholder="/folder, ~/folder or smb://server/share"
        onFocus={(e) => e.currentTarget.select()}
        onBlur={() => setEditing(false)}
        onKeyDown={(e) => {
          e.stopPropagation()
          if (e.key === 'Escape') setEditing(false)
          if (e.key === 'Enter') go(e.currentTarget.value)
        }}
        className={cx(inputCls, 'select-text')}
      />
    )
  }
  return (
    <nav
      ref={bar}
      aria-label="Location"
      onClick={(e) => e.target === e.currentTarget && setEditing(true)}
      className="flex h-8 min-w-0 cursor-text items-center overflow-x-auto rounded-lg border border-border bg-panel px-1 [scrollbar-width:none]"
    >
      {crumbs(pane.path, home, mountRoots(places)).map((c, i) => (
        <span key={c.path} className="flex shrink-0 items-center">
          {i > 0 && <ChevronRight className="size-3 text-text-3" />}
          <button data-drop={c.path.endsWith(ARCHIVE) ? undefined : c.path} onClick={() => navigate(pane.id, c.path)} className="max-w-48 truncate rounded px-1.5 py-0.5 hover:bg-hover">
            {c.label}
          </button>
        </span>
      ))}
    </nav>
  )
}

const AGES: { label: string; value: string; days: number }[] = [
  { label: 'Any time', value: '', days: 0 },
  { label: 'Today', value: '1', days: 1 },
  { label: 'This week', value: '7', days: 7 },
  { label: 'This year', value: '365', days: 365 },
]
const KINDS = [['', 'Any type'], ['folder', 'Folders'], ['image', 'Images'], ['video', 'Videos'], ['audio', 'Audio'], ['document', 'Documents'], ['archive', 'Archives']]
const SIZES = [[0, 'Any size'], [1_000_000, 'Over 1 MB'], [100_000_000, 'Over 100 MB'], [1_000_000_000, 'Over 1 GB']] as const

type Scope = 'here' | 'below' | 'computer'
interface Filters { scope: Scope; content: boolean; kind: string; days: number; minSize: number }
const NO_FILTERS: Filters = { scope: 'here', content: false, kind: '', days: 0, minSize: 0 }

function SearchBox({ pane }: { pane: Pane }) {
  const focus = useApp((s) => s.focusSearch)
  const index = useApp((s) => s.index)
  const input = useRef<HTMLInputElement>(null)
  const [text, setText] = useState('')
  const [filters, setFilters] = useState<Filters>(NO_FILTERS)
  const [open, setOpen] = useState(false)
  const first = useRef(focus)
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined)
  const real = isReal(pane.path)

  useEffect(() => {
    if (focus !== first.current) {
      input.current?.focus()
      input.current?.select()
      setOpen(true)
    }
    first.current = focus
  }, [focus])
  // Each folder starts with an empty box.
  useEffect(() => {
    setText(pane.filter || pane.search?.text || '')
    setFilters(pane.search ? { ...NO_FILTERS, scope: pane.search.scope, content: pane.search.content, kind: pane.search.kind, minSize: pane.search.minSize } : NO_FILTERS)
    setOpen(false)
  }, [pane.path, pane.id]) // eslint-disable-line react-hooks/exhaustive-deps

  const run = (value: string, f: Filters) => {
    clearTimeout(timer.current)
    const scope = !real && f.scope !== 'computer' ? 'here' : f.scope
    if (scope === 'here') {
      stopSearch(pane.id)
      updatePane(pane.id, { filter: value })
      return
    }
    if (!value.trim() && !f.kind) return stopSearch(pane.id)
    const after = f.days ? new Date().setHours(0, 0, 0, 0) - (f.days - 1) * 86_400_000 : 0
    // Waits for a pause in typing before walking the disk.
    timer.current = setTimeout(() => void runSearch(pane.id, { text: value, scope, content: f.content, kind: f.kind, after, minSize: f.minSize }), 250)
  }
  const change = (next: Partial<Filters>) => {
    const f = { ...filters, ...next }
    setFilters(f)
    run(text, f)
  }
  const clear = () => {
    clearTimeout(timer.current)
    setText('')
    setFilters(NO_FILTERS)
    setOpen(false)
    stopSearch(pane.id)
    updatePane(pane.id, { filter: '' })
  }

  const select = 'h-7 rounded-md border border-border bg-panel px-1.5 text-[12px]'
  return (
    <div className="relative w-64 shrink-0" onKeyDown={(e) => e.stopPropagation()}>
      <Search className="pointer-events-none absolute left-2.5 top-2 size-4 text-text-3" />
      <input
        ref={input}
        aria-label="Search"
        spellCheck={false}
        value={text}
        placeholder={filters.scope === 'computer' ? 'Search this computer' : filters.scope === 'below' ? 'Search inside this folder' : 'Filter, Enter to search'}
        onFocus={() => setOpen(true)}
        onChange={(e) => {
          setText(e.target.value)
          run(e.target.value, filters)
        }}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            clear()
            e.currentTarget.blur()
          }
          if (e.key === 'Enter') {
            if (filters.scope === 'here') change({ scope: real ? 'below' : 'computer' })
            else run(text, filters)
          }
          if (e.key === 'ArrowDown') {
            setOpen(false)
            document.querySelector<HTMLElement>('[data-pane-active] [data-doc-focus]')?.focus()
          }
        }}
        className={cx(inputCls, 'select-text pl-8 pr-8')}
      />
      {(text || pane.search) && (
        <IconBtn label="Clear search" tip={false} size="sm" className="absolute right-1 top-1" onClick={clear}>
          <X className="size-3.5" />
        </IconBtn>
      )}
      {open && (
        <div role="group" aria-label="Search options" className="pop-in absolute right-0 top-10 z-50 w-[360px] space-y-2 rounded-xl border border-border bg-elev p-3 shadow-[var(--shadow-pop)]">
          <div className="flex items-center justify-between">
            <Segmented
              label="Where to search"
              value={filters.scope}
              onChange={(scope) => change({ scope })}
              options={[{ value: 'here', label: 'This folder' }, { value: 'below', label: 'Subfolders' }, { value: 'computer', label: 'Computer' }]}
            />
            <IconBtn label="Close options" tip={false} size="sm" onClick={() => setOpen(false)}>
              <X className="size-3.5" />
            </IconBtn>
          </div>
          {filters.scope !== 'here' && (
            <>
              <div className="flex gap-1.5">
                <select aria-label="Type" className={select} value={filters.kind} onChange={(e) => change({ kind: e.target.value })}>
                  {KINDS.map(([v, l]) => <option key={v} value={v}>{l}</option>)}
                </select>
                {filters.scope === 'below' && (
                  <>
                    <select aria-label="Modified" className={select} value={String(filters.days || '')} onChange={(e) => change({ days: Number(e.target.value) })}>
                      {AGES.map((a) => <option key={a.value} value={a.value}>{a.label}</option>)}
                    </select>
                    <select aria-label="Size" className={select} value={filters.minSize} onChange={(e) => change({ minSize: Number(e.target.value) })}>
                      {SIZES.map(([v, l]) => <option key={v} value={v}>{l}</option>)}
                    </select>
                  </>
                )}
              </div>
              {filters.scope === 'below' && (
                <label className="flex items-center gap-2 text-[12.5px]">
                  <input type="checkbox" checked={filters.content} onChange={(e) => change({ content: e.target.checked })} />
                  Search inside files
                </label>
              )}
              <p className="text-[11.5px] text-text-3">
                {filters.scope === 'computer'
                  ? !index.enabled ? 'The index is turned off in Settings.' : index.building ? 'Indexing… results may be incomplete.' : `${index.names.toLocaleString()} names indexed.`
                  : 'Use * and ? as wildcards, or ext:pdf.'}
              </p>
            </>
          )}
        </div>
      )}
    </div>
  )
}

const SORTS: [SortKey, string][] = [['name', 'Name'], ['mtime', 'Date modified'], ['type', 'Type'], ['size', 'Size']]
const GROUPS: [GroupKey, string][] = [['none', 'No groups'], ['type', 'Type'], ['mtime', 'Date modified'], ['size', 'Size'], ['name', 'First letter']]
const VIEWS: [ViewMode, string, typeof List][] = [['details', 'Details', List], ['list', 'List', LayoutList], ['icons', 'Icons', LayoutGrid], ['columns', 'Columns', Columns3]]

export function Toolbar() {
  const pane = useApp(currentPane)
  const pref = useApp((s) => viewFor(currentPane(s).path, s.settings))
  const hidden = useApp((s) => s.settings.hidden)
  const preview = useApp((s) => s.settings.preview)
  const split = useApp((s) => s.tabs.find((t) => t.id === s.tab)!.panes.length > 1)
  const tab = useApp((s) => s.tabs.find((t) => t.id === s.tab)!)
  const update = useApp((s) => s.update)
  const pick = useApp((s) => s.info?.pick)
  const writable = isReal(pane.path) && !pane.search
  const chosen = pane.selected.size > 0
  const editable = chosen && !inArchive(pane.path) && pane.path !== TRASH

  const bar = (id: string, label: string, Icon: typeof Copy, enabled: boolean) => (
    <IconBtn label={label} shortcut={command(id)?.keys} disabled={!enabled} onClick={() => void runCommand(id)}>
      <Icon className="size-4" />
    </IconBtn>
  )

  return (
    <div className="shrink-0 border-b border-border bg-panel-2">
      <div className="flex items-center gap-1.5 px-2 pt-2">
        <IconBtn label="Back" shortcut="Alt-ArrowLeft" disabled={!pane.back.length} onClick={() => goBack(pane.id)}>
          <ArrowLeft className="size-4" />
        </IconBtn>
        <IconBtn label="Forward" shortcut="Alt-ArrowRight" disabled={!pane.forward.length} onClick={() => goForward(pane.id)}>
          <ArrowRight className="size-4" />
        </IconBtn>
        {bar('up', 'Up', ArrowUp, pane.path !== HOME && pane.path !== TRASH && (pane.path !== '/' || !!pane.search))}
        {bar('refresh', 'Refresh', RotateCw, true)}
        <div className="min-w-0 flex-1"><AddressBar pane={pane} /></div>
        <SearchBox pane={pane} />
      </div>
      <div className="flex items-center gap-0.5 px-2 py-1.5">
        {pane.path === TRASH ? (
          <button className="rounded-md px-2.5 py-1 text-[12.5px] hover:bg-hover" onClick={emptyTrash}>Empty trash</button>
        ) : (
          <Menu>
            <MenuTrigger asChild>
              <button disabled={!writable} className="flex h-7 items-center gap-1.5 rounded-md px-2 text-[12.5px] hover:bg-hover disabled:opacity-40">
                <Plus className="size-4 text-accent" /> New
              </button>
            </MenuTrigger>
            <MenuContent>
              <MenuItem icon={<FolderPlus />} shortcut="Mod-Shift-n" onSelect={() => void runCommand('new-folder')}>Folder</MenuItem>
              <MenuItem icon={<FilePlus />} onSelect={() => void runCommand('new-file')}>Empty file</MenuItem>
            </MenuContent>
          </Menu>
        )}
        <span className="mx-1 h-5 w-px bg-border" />
        {bar('cut', 'Cut', Scissors, editable)}
        {bar('copy', 'Copy', Copy, chosen && pane.path !== TRASH)}
        <IconBtn label="Paste" shortcut="Mod-v" disabled={!writable} onClick={() => void paste()}>
          <ClipboardPaste className="size-4" />
        </IconBtn>
        {bar('rename', 'Rename', Pencil, editable)}
        {bar('trash', pane.path === TRASH ? 'Delete for good' : 'Move to trash', Trash2, chosen && !inArchive(pane.path))}
        <span className="mx-1 h-5 w-px bg-border" />
        <Menu>
          <MenuTrigger asChild>
            <IconBtn label="Sort and group"><ArrowDownUp className="size-4" /></IconBtn>
          </MenuTrigger>
          <MenuContent>
            <MenuLabel>Sort by</MenuLabel>
            {SORTS.map(([key, label]) => (
              <MenuCheck key={key} checked={pref.sort.key === key} onSelect={() => setView(pane.path, { sort: { key, desc: pref.sort.desc } })}>{label}</MenuCheck>
            ))}
            <MenuCheck checked={pref.sort.desc} onSelect={() => setView(pane.path, { sort: { ...pref.sort, desc: !pref.sort.desc } })}>Reverse order</MenuCheck>
            <MenuSep />
            <MenuLabel>Group by</MenuLabel>
            {GROUPS.map(([key, label]) => (
              <MenuCheck key={key} checked={pref.group === key} onSelect={() => setView(pane.path, { group: key })}>{label}</MenuCheck>
            ))}
          </MenuContent>
        </Menu>
        <Menu>
          <MenuTrigger asChild>
            <IconBtn label="View">{(() => { const V = VIEWS.find((v) => v[0] === pref.view)![2]; return <V className="size-4" /> })()}</IconBtn>
          </MenuTrigger>
          <MenuContent>
            {VIEWS.map(([mode, label]) => (
              <MenuCheck key={mode} checked={pref.view === mode} onSelect={() => { setView(pane.path, { view: mode }); syncWatches() }}>{label}</MenuCheck>
            ))}
            <MenuSep />
            <MenuItem shortcut="Mod-=" onSelect={() => void runCommand('zoom-in')}>Bigger icons</MenuItem>
            <MenuItem shortcut="Mod--" onSelect={() => void runCommand('zoom-out')}>Smaller icons</MenuItem>
            <MenuSep />
            <MenuCheck checked={hidden} onSelect={() => void runCommand('hidden')}>Hidden files</MenuCheck>
          </MenuContent>
        </Menu>
        <div className="flex-1" />
        {update?.version && (
          <button onClick={() => void runCommand('settings')} className="mr-1 h-7 rounded-md bg-accent-soft px-2.5 text-[12px] font-medium text-accent-ink">
            {update.state === 'restart' ? 'Restart to update' : `Update ${update.version}`}
          </button>
        )}
        {split && (
          <>
            <IconBtn label="Synchronised browsing" shortcut="Mod-Shift-s" active={tab.sync} onClick={() => void runCommand('sync')}><RotateCw className="size-4" /></IconBtn>
            <IconBtn label="Compare folders" shortcut="Mod-Shift-d" active={tab.compare} onClick={() => void runCommand('compare')}><Eye className="size-4" /></IconBtn>
          </>
        )}
        {!pick && <IconBtn label="Split view" shortcut="F3" active={split} onClick={() => void runCommand('split')}><Columns2 className="size-4" /></IconBtn>}
        <IconBtn label="Preview pane" shortcut="Alt-p" active={preview} onClick={() => void runCommand('preview')}><PanelRight className="size-4" /></IconBtn>
        <Menu>
          <MenuTrigger asChild>
            <IconBtn label="More"><MoreHorizontal className="size-4" /></IconBtn>
          </MenuTrigger>
          <MenuContent align="end">
            {['undo', 'redo', '-', 'select-all', 'properties', 'connect', '-', 'sidebar', 'new-window', 'palette', 'settings'].map((id, i) => {
              if (id === '-') return <MenuSep key={i} />
              const c = command(id)
              return c && <MenuItem key={id} disabled={!available(c)} shortcut={c.keys} onSelect={() => void runCommand(id)}>{c.label}</MenuItem>
            })}
          </MenuContent>
        </Menu>
      </div>
    </div>
  )
}
