import { Clapperboard, Download, FileText, Folder, HardDrive, House, Image, Monitor, Music, Network, Pin, PlugZap, Trash2, Unplug, Usb } from 'lucide-react'
import { api, type Place } from '../lib/ipc'
import { HOME, TRASH, basename, show } from '../lib/files'
import { CtxContent, CtxItem, CtxMenu, CtxTrigger, IconBtn, cx } from '../ui'
import { unpin } from './actions'
import { runCommand } from './commands'
import { addTab, attempt, currentPane, loadPlaces, navigate, useApp } from './store'

export const PLACE_ICONS: Record<string, typeof House> = {
  home: House, desktop: Monitor, documents: FileText, downloads: Download, pictures: Image, music: Music, videos: Clapperboard,
  disk: HardDrive, usb: Usb, network: Network, pin: Pin, folder: Folder, trash: Trash2,
}

async function go(place: Place, newTab = false) {
  let path = place.path
  if (!path && place.can_mount) path = (await attempt(() => api.mount(place.id))) ?? null
  if (!path) return
  void loadPlaces()
  if (newTab) addTab(path, true)
  else navigate(currentPane().id, path)
}

async function eject(place: Place) {
  // Leave the drive first, or it is busy.
  const pane = currentPane()
  if (place.path && (pane.path === place.path || pane.path.startsWith(`${place.path}/`))) navigate(pane.id, HOME)
  await attempt(() => api.unmount(place.id))
  void loadPlaces()
}

function Entry({ name, path, icon, onOpen, onNewTab, drop, menu, trailing }: {
  name: string; path: string | null; icon: string; onOpen: () => void; onNewTab?: () => void; drop?: string | null; menu?: React.ReactNode; trailing?: React.ReactNode
}) {
  const here = useApp((s) => {
    const tab = s.tabs.find((t) => t.id === s.tab)!
    return tab.panes[tab.active].path === path
  })
  const over = useApp((s) => !!drop && s.drag?.over === drop)
  const Icon = PLACE_ICONS[icon] ?? Folder
  const row = (
    <li className={cx('group flex items-center rounded-md pr-1', here ? 'bg-accent-soft text-accent-ink' : 'text-text-2 hover:bg-hover hover:text-text', over && 'ring-2 ring-inset ring-accent')}>
      <button
        data-drop={drop ?? undefined}
        aria-current={here ? 'page' : undefined}
        onClick={onOpen}
        onAuxClick={(e) => e.button === 1 && onNewTab?.()}
        className="flex min-w-0 flex-1 items-center gap-2.5 px-2.5 py-1.5 text-left text-[13px]"
      >
        <Icon className="size-4 shrink-0" />
        <span className="truncate">{name}</span>
      </button>
      {trailing}
    </li>
  )
  if (!menu) return row
  return (
    <CtxMenu>
      <CtxTrigger asChild>{row}</CtxTrigger>
      <CtxContent>{menu}</CtxContent>
    </CtxMenu>
  )
}

const Heading = ({ children }: { children: string }) => <li className="px-2.5 pb-1 pt-3 text-[11px] font-semibold uppercase tracking-wide text-text-3">{children}</li>

export function Sidebar() {
  const places = useApp((s) => s.places)
  const favorites = useApp((s) => s.settings.favorites)
  const folder = (p: Place) => (
    <Entry
      key={p.name}
      name={p.name}
      path={p.path}
      icon={p.icon}
      drop={p.path}
      onOpen={() => void go(p)}
      onNewTab={() => void go(p, true)}
      menu={<CtxItem onSelect={() => void go(p, true)}>Open in new tab</CtxItem>}
    />
  )
  const drive = (p: Place) => (
    <Entry
      key={p.id || p.name}
      name={p.name}
      path={p.path}
      icon={p.icon}
      drop={p.path}
      onOpen={() => void go(p)}
      onNewTab={() => void go(p, true)}
      trailing={p.can_unmount && (
        <IconBtn label={`Eject ${p.name}`} size="sm" onClick={() => void eject(p)}>
          <Unplug className="size-3.5" />
        </IconBtn>
      )}
    />
  )
  return (
    <nav aria-label="Places" data-drop="favorites" className="w-52 shrink-0 overflow-y-auto border-r border-border bg-panel-2 px-2 pb-3 pt-2">
      <ul>
        <Entry name="Home" path={HOME} icon="home" onOpen={() => navigate(currentPane().id, HOME)} onNewTab={() => addTab(HOME, true)} />
        {places.folders.map((p) => folder(p.icon === 'home' ? { ...p, name: 'Home folder', icon: 'folder' } : p))}
        {favorites.length > 0 && <Heading>Pinned</Heading>}
        {favorites.map((path) => (
          <Entry
            key={path}
            name={show(basename(path))}
            path={path}
            icon="pin"
            drop={path}
            onOpen={() => navigate(currentPane().id, path)}
            onNewTab={() => addTab(path, true)}
            menu={<CtxItem onSelect={() => unpin(path)}>Unpin from sidebar</CtxItem>}
          />
        ))}
        <Heading>Drives</Heading>
        {places.drives.map(drive)}
        <Heading>Network</Heading>
        {places.network.map(drive)}
        <li>
          <button onClick={() => void runCommand('connect')} className="flex w-full items-center gap-2.5 rounded-md px-2.5 py-1.5 text-[13px] text-text-2 hover:bg-hover hover:text-text">
            <PlugZap className="size-4" /> Connect to server…
          </button>
        </li>
        <li className="my-2 border-t border-border" />
        <Entry name="Trash" path={TRASH} icon="trash" drop={TRASH} onOpen={() => navigate(currentPane().id, TRASH)} onNewTab={() => addTab(TRASH, true)} />
      </ul>
    </nav>
  )
}
