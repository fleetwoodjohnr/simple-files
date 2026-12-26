// The list of files in a pane: details, list and icons share one virtualised grid (rows of a fixed
// height, one or many cells wide), so a folder of 100,000 files costs what is on screen.
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { ArrowDown, ArrowUp, FolderOpen, SearchX } from 'lucide-react'
import { TRASH, compareFolders, date, grouped, parent, show, size, sortItems, typeLabel, type Item, type SortKey } from '../../lib/files'
import { cx } from '../../ui'
import { accept, applyRename, open } from '../actions'
import { startDrag } from '../drag'
import { addTab, findPane, focusPane, goUp, set, setView, updatePane, useApp, viewFor, wanted, type Pane, type ViewPref } from '../store'
import { Thumb } from './icons'

const ROW = 30
const HEADER = 30

interface Row { top: number; height: number; label?: string; start: number; items: Item[] }

export function useVisible(pane: Pane) {
  const listing = useApp((s) => s.listings[pane.id])
  const hidden = useApp((s) => s.settings.hidden)
  const pref = useApp((s) => viewFor(pane.path, s.settings))
  const pick = useApp((s) => s.info?.pick)
  const pickFilter = useApp((s) => s.pickFilter)
  const fits = useMemo(() => wanted(pick, pickFilter), [pick, pickFilter])
  const items = useMemo(() => {
    if (pane.search) {
      const found = pane.search.items.filter(fits)
      // The whole-computer index already ranks its answers.
      return pane.search.scope === 'computer' && !pane.search.content ? found : sortItems(found, pref.sort)
    }
    const filter = pane.filter.toLowerCase()
    const all = listing?.items ?? []
    const shown = all.filter((i) => fits(i) && (hidden || pane.path === TRASH || !i.name.startsWith('.')) && (!filter || i.name.toLowerCase().includes(filter)))
    return sortItems(shown, pref.sort)
  }, [listing, hidden, pane.path, pane.filter, pane.search, pref.sort, fits])
  return { items, listing, pref }
}

function Rename({ item, center }: { item: Item; center?: boolean }) {
  const done = useRef(false)
  const finish = (value: string | null) => {
    if (done.current) return
    done.current = true
    if (value && value !== item.name) void applyRename([[item.path, value]])
    else set({ renaming: null })
    requestAnimationFrame(() => document.querySelector<HTMLElement>('[data-pane-active] [data-doc-focus]')?.focus())
  }
  return (
    <input
      aria-label="New name"
      defaultValue={item.name}
      autoFocus
      spellCheck={false}
      onFocus={(e) => {
        // The name without its extension, ready to type over.
        const dot = item.dir ? -1 : item.name.lastIndexOf('.')
        e.currentTarget.setSelectionRange(0, dot > 0 ? dot : item.name.length)
      }}
      onPointerDown={(e) => e.stopPropagation()}
      onDoubleClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        e.stopPropagation()
        if (e.key === 'Enter') finish(e.currentTarget.value)
        if (e.key === 'Escape') finish(null)
      }}
      onBlur={(e) => finish(e.currentTarget.value)}
      className={cx('select-text rounded border border-accent bg-panel px-1 text-[13px] text-text outline-none', center ? 'w-full text-center' : 'min-w-0 flex-1')}
    />
  )
}

/** Column titles of the details view; also how it is sorted. */
function Columns({ pane, pref, grid }: { pane: Pane; pref: ViewPref; grid: string }) {
  const special = pane.path === TRASH ? ['Original location', 'Deleted'] : pane.search ? ['Folder', 'Modified'] : ['Type', 'Modified']
  const columns: [SortKey, string, boolean?][] = [
    ['name', 'Name'],
    [pane.path === TRASH || pane.search ? 'from' : 'type', special[0]],
    ['mtime', special[1]],
    ['size', 'Size', true],
  ]
  return (
    <div className={cx('sticky top-0 z-10 grid border-b border-border bg-panel px-2 text-[12px] text-text-2', grid)} role="row">
      {columns.map(([key, label, right]) => {
        const on = pref.sort.key === key
        return (
          <button
            key={key}
            role="columnheader"
            aria-sort={on ? (pref.sort.desc ? 'descending' : 'ascending') : 'none'}
            onClick={() => setView(pane.path, { sort: { key, desc: on ? !pref.sort.desc : key === 'mtime' || key === 'size' } })}
            className={cx('flex h-8 items-center gap-1 rounded px-2 hover:bg-hover', right && 'justify-end')}
          >
            {label}
            {on && (pref.sort.desc ? <ArrowDown className="size-3" /> : <ArrowUp className="size-3" />)}
          </button>
        )
      })}
    </div>
  )
}

export function Browser({ pane, active }: { pane: Pane; active: boolean }) {
  const { items, listing, pref } = useVisible(pane)
  // Search results are always a table: it says where each one is, or which line matched.
  const view = pane.search || pref.view === 'columns' ? 'details' : pref.view
  const pick = useApp((s) => s.info?.pick)
  const singleClick = useApp((s) => s.settings.singleClick)
  // In a dialog one click must not already answer the program.
  const opensAtOnce = (item: Item) => singleClick && !(pick && !item.dir)
  const renaming = useApp((s) => (s.renaming?.pane === pane.id ? s.renaming.key : null))
  const cut = useApp((s) => s.cut)
  const over = useApp((s) => s.drag?.over)
  const compare = useApp((s) => s.tabs.find((t) => t.panes.some((p) => p.id === pane.id))?.compare)
  const otherItems = useApp((s) => {
    const tab = s.tabs.find((t) => t.panes.some((p) => p.id === pane.id))
    const other = tab?.compare ? tab.panes.find((p) => p.id !== pane.id) : undefined
    return other ? s.listings[other.id]?.items : undefined
  })
  const marks = useMemo(() => (compare && otherItems ? compareFolders(items, otherItems) : null), [compare, items, otherItems])

  const scroller = useRef<HTMLDivElement>(null)
  const [box, setBox] = useState({ width: 800, height: 600 })
  const [top, setTop] = useState(0)
  const [marquee, setMarquee] = useState<{ x: number; y: number; w: number; h: number } | null>(null)

  useEffect(() => {
    const el = scroller.current!
    const observer = new ResizeObserver(() => setBox({ width: el.clientWidth, height: el.clientHeight }))
    observer.observe(el)
    return () => observer.disconnect()
  }, [])

  useLayoutEffect(() => {
    scroller.current!.scrollTop = 0
    setTop(0)
    if (active) scroller.current!.focus({ preventScroll: true })
    // Only when the folder changes.
  }, [pane.path]) // eslint-disable-line react-hooks/exhaustive-deps

  const tile = view === 'icons' ? pref.tile + 36 : 250
  const cols = view === 'details' ? 1 : Math.max(1, Math.floor((box.width - 16) / tile))
  const height = view === 'icons' ? pref.tile + 56 : ROW
  const headerTop = view === 'details' ? 33 : 0

  const { rows, total, ordered } = useMemo(() => {
    const rows: Row[] = []
    const ordered: Item[] = []
    let y = 0
    for (const group of grouped(items, pref.group)) {
      if (group.label) {
        rows.push({ top: y, height: HEADER, label: `${group.label} (${group.items.length})`, start: ordered.length, items: [] })
        y += HEADER
      }
      for (let i = 0; i < group.items.length; i += cols) {
        rows.push({ top: y, height, start: ordered.length + i, items: group.items.slice(i, i + cols) })
        y += height
      }
      for (const item of group.items) ordered.push(item)
    }
    return { rows, total: y, ordered }
  }, [items, pref.group, cols, height])

  // The first row on screen, by bisection.
  let low = 0
  let high = rows.length
  while (low < high) {
    const mid = (low + high) >> 1
    if (rows[mid].top + rows[mid].height < top - 200) low = mid + 1
    else high = mid
  }
  const visible: Row[] = []
  for (let i = low; i < rows.length && rows[i].top < top + box.height + 200; i++) visible.push(rows[i])

  const reveal = (key: string) => {
    const row = rows.find((r) => r.items.some((i) => i.key === key))
    const el = scroller.current!
    if (!row) return
    if (row.top < el.scrollTop) el.scrollTop = row.top
    else if (row.top + row.height + headerTop > el.scrollTop + el.clientHeight) el.scrollTop = row.top + row.height + headerTop - el.clientHeight
  }

  // A new or renamed item scrolls into view.
  const target = renaming ?? (pane.selected.size === 1 ? [...pane.selected][0] : null)
  useLayoutEffect(() => {
    if (target) reveal(target)
  }, [target, rows.length]) // eslint-disable-line react-hooks/exhaustive-deps

  const choose = (keys: Iterable<string>, cursor: string | null, anchor = cursor) => updatePane(pane.id, { selected: new Set(keys), cursor, anchor })

  const extend = (to: string) => {
    const a = ordered.findIndex((i) => i.key === (pane.anchor ?? ordered[0]?.key))
    const b = ordered.findIndex((i) => i.key === to)
    if (a < 0 || b < 0) return choose([to], to)
    choose(ordered.slice(Math.min(a, b), Math.max(a, b) + 1).map((i) => i.key), to, ordered[a].key)
  }

  const click = (item: Item, e: React.MouseEvent) => {
    if (pick && !pick.multiple) choose([item.key], item.key)
    else if (e.shiftKey) extend(item.key)
    else if (e.ctrlKey || e.metaKey) {
      const next = new Set(pane.selected)
      if (!next.delete(item.key)) next.add(item.key)
      choose(next, item.key)
    } else {
      choose([item.key], item.key)
      if (opensAtOnce(item)) void open(item, pane)
    }
  }

  const typed = useRef({ text: '', at: 0 })
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.target !== scroller.current) return
    const current = findPane(pane.id)!
    const at = ordered.findIndex((i) => i.key === current.cursor)
    const itemRows = rows.filter((r) => r.items.length)
    const rowAt = itemRows.findIndex((r) => at >= r.start && at < r.start + r.items.length)
    const column = rowAt < 0 ? 0 : at - itemRows[rowAt].start
    const vertical = (by: number) => {
      if (at < 0) return 0
      const row = itemRows[Math.max(0, Math.min(itemRows.length - 1, rowAt + by))]
      return row.start + Math.min(column, row.items.length - 1)
    }
    const page = Math.max(1, Math.floor(box.height / height) - 1)
    let next: number | null = null
    if (e.ctrlKey && !['Home', 'End', ' ', 'ArrowUp', 'ArrowDown'].includes(e.key)) return
    if (e.altKey) return
    switch (e.key) {
      case 'ArrowDown': next = vertical(1); break
      case 'ArrowUp': next = vertical(-1); break
      case 'ArrowRight': if (cols === 1) return; next = at + 1; break
      case 'ArrowLeft': if (cols === 1) return; next = at - 1; break
      case 'PageDown': next = vertical(page); break
      case 'PageUp': next = vertical(-page); break
      case 'Home': next = 0; break
      case 'End': next = ordered.length - 1; break
      case 'Enter': {
        if (pick) {
          void accept()
          break
        }
        const chosen = ordered.filter((i) => current.selected.has(i.key))
        chosen.slice(0, 10).forEach((i, n) => void open(i, pane, e.ctrlKey || n > 0))
        break
      }
      case 'Backspace': goUp(pane.id); break
      case 'Escape':
        if (current.filter) updatePane(pane.id, { filter: '' })
        else if (pick) return
        else choose([], current.cursor)
        break
      case ' ':
        if (e.ctrlKey && at >= 0) {
          const chosen = new Set(current.selected)
          if (!chosen.delete(ordered[at].key)) chosen.add(ordered[at].key)
          updatePane(pane.id, { selected: chosen })
        } else if (current.selected.size) set((s) => ({ quick: !s.quick }))
        break
      default: {
        // Typing jumps to a name.
        if (e.key.length !== 1 || e.ctrlKey || e.metaKey) return
        const now = Date.now()
        const t = typed.current
        t.text = now - t.at > 800 ? e.key.toLowerCase() : t.text + e.key.toLowerCase()
        t.at = now
        const from = t.text.length === 1 ? at + 1 : Math.max(at, 0)
        const found = [...ordered.slice(from), ...ordered.slice(0, from)].find((i) => i.name.toLowerCase().startsWith(t.text))
        if (found) {
          choose([found.key], found.key)
          reveal(found.key)
        }
        e.preventDefault()
        return
      }
    }
    e.preventDefault()
    if (next === null || !ordered.length) return
    const item = ordered[Math.max(0, Math.min(ordered.length - 1, next))]
    if (e.shiftKey) extend(item.key)
    else if (e.ctrlKey) updatePane(pane.id, { cursor: item.key })
    else choose([item.key], item.key)
    reveal(item.key)
  }

  // Dragging on empty space draws a box and selects what it touches.
  const startMarquee = (e: React.PointerEvent) => {
    const el = scroller.current!
    if (e.button !== 0 || (e.target as HTMLElement).closest('[data-key], [role=row], input')) return
    if (e.nativeEvent.offsetX > el.clientWidth) return // the scroll bar
    const keep = e.ctrlKey ? new Set(findPane(pane.id)!.selected) : new Set<string>()
    choose(keep, null)
    const point = (ev: { clientX: number; clientY: number }) => {
      const r = el.getBoundingClientRect()
      return { x: ev.clientX - r.left, y: ev.clientY - r.top + el.scrollTop - headerTop }
    }
    const from = point(e)
    const cell = (box.width - 16) / cols
    const move = (ev: PointerEvent) => {
      const to = point(ev)
      const [x1, x2, y1, y2] = [Math.min(from.x, to.x), Math.max(from.x, to.x), Math.min(from.y, to.y), Math.max(from.y, to.y)]
      if (x2 - x1 < 4 && y2 - y1 < 4) return
      setMarquee({ x: x1, y: y1 + headerTop, w: x2 - x1, h: y2 - y1 })
      const next = new Set(keep)
      for (const row of rows) {
        if (row.top + row.height < y1 || row.top > y2) continue
        row.items.forEach((item, i) => {
          const left = 8 + i * cell
          if (left + cell >= x1 && left <= x2) next.add(item.key)
        })
      }
      updatePane(pane.id, { selected: next })
    }
    const up = () => {
      setMarquee(null)
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerup', up)
    }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', up)
  }

  // The middle columns give way first, so that half a window still shows the size.
  const grid = 'grid-cols-[minmax(160px,1fr)_minmax(0,140px)_minmax(0,180px)_80px]'

  const cell = (item: Item) => {
    const selected = pane.selected.has(item.key)
    const mark = marks?.get(item.key)
    const shared = {
      'data-key': item.key,
      'data-drop': item.dir && pane.path !== TRASH ? item.path : undefined,
      role: view === 'details' ? 'row' : 'option',
      'aria-selected': selected,
      title: view === 'icons' ? show(item.name) : item.line ? show(item.line) : undefined,
      onClick: (e: React.MouseEvent) => click(item, e),
      onDoubleClick: () => !opensAtOnce(item) && void open(item, pane),
      onAuxClick: (e: React.MouseEvent) => e.button === 1 && item.dir && addTab(item.path, true),
      onContextMenu: () => !selected && choose([item.key], item.key),
      onPointerDown: (e: React.PointerEvent) => {
        if (e.shiftKey || e.ctrlKey) return
        startDrag(e, () => {
          const current = findPane(pane.id)!
          if (!current.selected.has(item.key)) choose([item.key], item.key)
          const chosen = findPane(pane.id)!.selected
          return pane.path === TRASH ? [] : ordered.filter((i) => chosen.has(i.key)).map((i) => i.path)
        })
      },
    }
    const state = cx(
      'rounded-md outline-none',
      selected ? 'bg-accent-soft' : 'hover:bg-hover',
      pane.cursor === item.key && active && 'ring-1 ring-inset ring-accent/50',
      over === item.path && item.dir && 'ring-2 ring-inset ring-accent',
      mark === 'only' && 'bg-[color-mix(in_oklab,var(--success)_18%,transparent)]',
      mark === 'differs' && 'bg-[color-mix(in_oklab,var(--warn)_22%,transparent)]',
    )
    const faded = (cut.has(item.path) || item.name.startsWith('.')) && 'opacity-55'
    const label = show(item.name)
    // The colour, in words.
    const said = mark && <span className="sr-only">{mark === 'only' ? 'Only in this folder' : 'Different in the other folder'}</span>
    if (view === 'icons') {
      return (
        <div key={item.key} {...shared} className={cx(state, 'flex min-w-0 flex-col items-center gap-1.5 p-1.5')} style={{ height: height - 4 }}>
          <span className={cx('flex items-center justify-center', faded)} style={{ width: pref.tile, height: pref.tile }}>
            <Thumb item={item} size={pref.tile} />
          </span>
          {renaming === item.key ? <Rename item={item} center /> : <span className="line-clamp-2 w-full break-all text-center text-[12px] leading-tight">{label}</span>}
          {said}
        </div>
      )
    }
    const name = (
      <span className="flex min-w-0 items-center gap-2">
        <span className={cx('inline-flex shrink-0', faded)}><Thumb item={item} size={18} /></span>
        {renaming === item.key ? <Rename item={item} /> : <span className="truncate">{label}</span>}
        {said}
      </span>
    )
    if (view === 'list') {
      return <div key={item.key} {...shared} className={cx(state, 'flex min-w-0 items-center px-2')} style={{ height: height - 2 }}>{name}</div>
    }
    const where = item.from === undefined ? typeLabel(item) : show(item.from)
    return (
      <div key={item.key} {...shared} className={cx(state, 'grid items-center', grid)} style={{ height: height - 2 }}>
        <span className="min-w-0 px-2" role="cell">{name}</span>
        <span className="truncate px-2 text-text-2" role="cell">{item.line ? <span className="italic">{show(item.line)}</span> : where}</span>
        <span className="tabular truncate px-2 text-text-2" role="cell">{date(item.mtime)}</span>
        <span className="tabular truncate px-2 text-right text-text-2" role="cell">{item.dir ? '' : size(item.size)}</span>
      </div>
    )
  }

  const searching = pane.search?.running
  const empty = !rows.length && !listing?.loading && !searching
  return (
    <div
      ref={scroller}
      data-doc-focus
      data-drop={pane.path === TRASH ? 'trash:' : pane.path}
      tabIndex={0}
      role={view === 'details' ? 'grid' : 'listbox'}
      aria-label={pane.search ? 'Search results' : 'Files'}
      aria-multiselectable
      onScroll={(e) => setTop(e.currentTarget.scrollTop)}
      onKeyDown={onKeyDown}
      onPointerDown={(e) => {
        focusPane(pane.id)
        startMarquee(e)
      }}
      onAuxClick={(e) => e.button === 1 && e.preventDefault()}
      className="relative h-full overflow-y-auto overflow-x-hidden outline-none"
    >
      {view === 'details' && <Columns pane={pane} pref={pref} grid={grid} />}
      <div className="relative" style={{ height: total + 24 }}>
        {visible.map((row) => (
          <div key={row.label ?? row.items[0].key} className="absolute inset-x-2" style={{ top: row.top, height: row.height }}>
            {row.label ? (
              <div className="flex h-full items-end px-2 pb-1 text-[12px] font-semibold text-accent-ink">{row.label}</div>
            ) : view === 'details' ? (
              cell(row.items[0])
            ) : (
              <div className="grid gap-x-1" style={{ gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))` }}>{row.items.map(cell)}</div>
            )}
          </div>
        ))}
      </div>
      {marquee && <div className="pointer-events-none absolute border border-accent bg-accent-soft" style={{ left: marquee.x, top: marquee.y, width: marquee.w, height: marquee.h }} />}
      {listing?.error && !pane.search && <p role="alert" className="absolute inset-x-0 top-24 px-6 text-center text-text-2">{listing.error}</p>}
      {empty && !listing?.error && (
        <div className="pointer-events-none absolute inset-x-0 top-24 flex flex-col items-center gap-2 text-text-3">
          {pane.search || pane.filter ? <SearchX className="size-10" strokeWidth={1.2} /> : <FolderOpen className="size-10" strokeWidth={1.2} />}
          <p>{pane.search ? 'Nothing found' : pane.filter ? 'No names here match. Press Enter to search inside folders.' : pane.path === TRASH ? 'The trash is empty' : 'This folder is empty'}</p>
        </div>
      )}
    </div>
  )
}

export const folderOf = (item: Item) => parent(item.path)
