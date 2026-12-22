// Tabs in the title bar, as in Windows 11 Explorer: drag to reorder, drag down to tear off.
import { useEffect, useRef, useState } from 'react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { FileArchive, Folder, HardDrive, House, Minus, Plus, Square, Trash2, X } from 'lucide-react'
import { api } from '../lib/ipc'
import { HOME, TRASH, inArchive, show } from '../lib/files'
import { CtxContent, CtxItem, CtxMenu, CtxSep, CtxTrigger, IconBtn, cx } from '../ui'
import { runCommand } from './commands'
import { addTab, attempt, closeTab, get, selectTab, set, syncWatches, title, useApp, type Tab } from './store'

const icon = (path: string) => (path === HOME ? House : path === TRASH ? Trash2 : inArchive(path) ? FileArchive : path === '/' ? HardDrive : Folder)

/** Moves a tab into a window of its own. */
function tearOff(tab: Tab) {
  if (get().tabs.length < 2) return
  void attempt(async () => {
    await api.newWindow(tab.panes.map((p) => p.path))
    closeTab(tab.id)
  })
}

function duplicate(tab: Tab) {
  selectTab(tab.id)
  addTab(tab.panes[tab.active].path)
}

function closeOthers(keep: Tab, onlyRight = false) {
  const tabs = get().tabs
  const at = tabs.findIndex((t) => t.id === keep.id)
  selectTab(keep.id)
  tabs.filter((t, i) => t.id !== keep.id && (!onlyRight || i > at)).forEach((t) => closeTab(t.id))
}

export function TabBar() {
  const tabs = useApp((s) => s.tabs)
  const active = useApp((s) => s.tab)
  const system = useApp((s) => s.info?.config.system_titlebar)
  const strip = useRef<HTMLDivElement>(null)
  const [maximized, setMaximized] = useState(false)

  useEffect(() => {
    strip.current?.querySelector(`[data-tab="${active}"]`)?.scrollIntoView({ inline: 'nearest', block: 'nearest' })
  }, [active, tabs.length])

  useEffect(() => {
    const window_ = getCurrentWindow()
    const check = () => void window_.isMaximized().then(setMaximized).catch(() => {})
    check()
    window.addEventListener('resize', check)
    return () => window.removeEventListener('resize', check)
  }, [])

  const press = (tab: Tab) => (e: React.PointerEvent) => {
    if (e.button !== 0 || (e.target as HTMLElement).closest('button[aria-label^=Close]')) return
    selectTab(tab.id)
    const move = (ev: PointerEvent) => {
      const over = Number(document.elementFromPoint(ev.clientX, ev.clientY)?.closest<HTMLElement>('[data-tab]')?.dataset.tab)
      if (!over || over === tab.id) return
      // Reorder as the pointer passes over the others.
      set((s) => {
        const next = [...s.tabs]
        const from = next.findIndex((t) => t.id === tab.id)
        const to = next.findIndex((t) => t.id === over)
        next.splice(to, 0, ...next.splice(from, 1))
        return { tabs: next }
      })
    }
    const up = (ev: PointerEvent) => {
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerup', up)
      const bottom = strip.current?.getBoundingClientRect().bottom ?? 0
      if (ev.clientY > bottom + 60 || ev.clientY < -20) tearOff(tab)
      else syncWatches()
    }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', up)
  }

  return (
    <header data-tauri-drag-region className="flex h-10 shrink-0 items-end gap-1 bg-workspace pl-2">
      <div ref={strip} role="tablist" aria-label="Tabs" className="flex min-w-0 items-end gap-0.5 overflow-x-auto [scrollbar-width:none]">
        {tabs.map((tab) => {
          const path = tab.panes[tab.active].path
          const Icon = icon(path)
          const on = tab.id === active
          return (
            <CtxMenu key={tab.id}>
              <CtxTrigger asChild>
                <div
                  data-tab={tab.id}
                  onPointerDown={press(tab)}
                  onAuxClick={(e) => e.button === 1 && closeTab(tab.id)}
                  className={cx('group flex h-8 w-52 min-w-24 shrink items-center gap-2 rounded-t-lg pl-3 pr-1', on ? 'bg-panel-2' : 'text-text-2 hover:bg-hover')}
                >
                  <Icon className="size-3.5 shrink-0 text-accent" />
                  <button role="tab" aria-selected={on} onClick={() => selectTab(tab.id)} title={show(path)} className="min-w-0 flex-1 truncate text-left text-[12.5px]">
                    {title(path)}
                  </button>
                  <IconBtn label={`Close ${title(path)}`} tip={false} size="sm" onClick={() => closeTab(tab.id)} className={cx(!on && 'opacity-0 group-hover:opacity-100 focus-visible:opacity-100')}>
                    <X className="size-3.5" />
                  </IconBtn>
                </div>
              </CtxTrigger>
              <CtxContent>
                <CtxItem shortcut="Mod-t" onSelect={() => void runCommand('new-tab')}>New tab</CtxItem>
                <CtxItem onSelect={() => duplicate(tab)}>Duplicate tab</CtxItem>
                <CtxItem disabled={tabs.length < 2} onSelect={() => tearOff(tab)}>Move to new window</CtxItem>
                <CtxSep />
                <CtxItem shortcut="Mod-w" onSelect={() => closeTab(tab.id)}>Close tab</CtxItem>
                <CtxItem disabled={tabs.length < 2} onSelect={() => closeOthers(tab)}>Close other tabs</CtxItem>
                <CtxItem disabled={tabs[tabs.length - 1].id === tab.id} onSelect={() => closeOthers(tab, true)}>Close tabs to the right</CtxItem>
                <CtxSep />
                <CtxItem shortcut="Mod-Shift-t" onSelect={() => void runCommand('reopen-tab')}>Reopen closed tab</CtxItem>
              </CtxContent>
            </CtxMenu>
          )
        })}
      </div>
      <IconBtn label="New tab" shortcut="Mod-t" className="mb-0.5" onClick={() => void runCommand('new-tab')}>
        <Plus className="size-4" />
      </IconBtn>
      {/* Empty title bar: drag to move the window, double-click to maximise. */}
      <div data-tauri-drag-region className="h-full min-w-8 flex-1" />
      {!system && (
        <div className="flex h-full items-center gap-0.5 pr-1.5">
          <IconBtn label="Minimise" tip={false} onClick={() => void getCurrentWindow().minimize()}>
            <Minus className="size-4" />
          </IconBtn>
          <IconBtn label={maximized ? 'Restore window' : 'Maximise'} tip={false} onClick={() => void getCurrentWindow().toggleMaximize()}>
            <Square className="size-3.5" />
          </IconBtn>
          <IconBtn label="Close window" tip={false} className="hover:bg-danger-strong hover:text-white" onClick={() => void getCurrentWindow().close()}>
            <X className="size-4" />
          </IconBtn>
        </div>
      )}
    </header>
  )
}
