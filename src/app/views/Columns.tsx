// Columns view: the folders above the current one beside it, newest on the right.
import { useEffect, useMemo, useState } from 'react'
import { ChevronRight } from 'lucide-react'
import { api } from '../../lib/ipc'
import { inArchive, parent, show, sortItems, type Item } from '../../lib/files'
import { cx } from '../../ui'
import { navigate, toItem, useApp, wanted, type Pane } from '../store'
import { Browser } from './Browser'
import { Thumb } from './icons'

function Above({ pane, path, child }: { pane: Pane; path: string; child: string }) {
  const hidden = useApp((s) => s.settings.hidden)
  const listing = useApp((s) => s.listings[pane.id])
  const [items, setItems] = useState<Item[]>([])
  useEffect(() => {
    let current = true
    api.list(path).then((list) => current && setItems(list.map((e) => toItem(path, e))), () => current && setItems([]))
    return () => {
      current = false
    }
    // Re-read when the pane is, which is when something changed.
  }, [path, listing])
  const pick = useApp((s) => s.info?.pick)
  const pickFilter = useApp((s) => s.pickFilter)
  const fits = useMemo(() => wanted(pick, pickFilter), [pick, pickFilter])
  const shown = useMemo(() => sortItems(items.filter((i) => fits(i)).filter((i) => hidden || !i.name.startsWith('.') || i.path === child), { key: 'name', desc: false }), [items, hidden, child, fits])
  return (
    <ul className="w-52 shrink-0 overflow-y-auto border-r border-border p-1" aria-label={`Folder ${show(path)}`}>
      {shown.slice(0, 2000).map((item) => {
        const on = item.path === child
        return (
          <li key={item.key}>
            <button
              ref={on ? (el) => el?.scrollIntoView({ block: 'nearest' }) : undefined}
              data-drop={item.dir ? item.path : undefined}
              onClick={() => (item.dir ? navigate(pane.id, item.path) : navigate(pane.id, path, { select: item.path }))}
              className={cx('flex w-full items-center gap-2 rounded-md px-2 py-1 text-left', on ? 'bg-accent-soft' : 'hover:bg-hover')}
            >
              <Thumb item={item} size={16} />
              <span className="min-w-0 flex-1 truncate">{show(item.name)}</span>
              {item.dir && <ChevronRight className="size-3 shrink-0 text-text-3" />}
            </button>
          </li>
        )
      })}
    </ul>
  )
}

export function ColumnsView({ pane, active }: { pane: Pane; active: boolean }) {
  const above: { path: string; child: string }[] = []
  let at = pane.path
  while (above.length < 3 && !inArchive(at) && at.startsWith('/') && at !== '/') {
    above.unshift({ path: parent(at), child: at })
    at = parent(at)
  }
  return (
    <div className="flex h-full min-w-0">
      <div className="flex min-w-0 max-w-[65%] overflow-x-auto">
        {!pane.search && above.map((c) => <Above key={c.path} pane={pane} {...c} />)}
      </div>
      <div className="min-w-64 flex-1">
        <Browser pane={pane} active={active} />
      </div>
    </div>
  )
}
