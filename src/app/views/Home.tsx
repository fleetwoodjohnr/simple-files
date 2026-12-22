// The first page: your folders, drives and recently opened files.
import { api } from '../../lib/ipc'
import { basename, parent, show, size } from '../../lib/files'
import { PLACE_ICONS } from '../Sidebar'
import { open } from '../actions'
import { addTab, attempt, currentPane, loadPlaces, navigate, saveSettings, toItem, useApp, type Pane } from '../store'
import { KindIcon } from './icons'

const card = 'flex items-center gap-3 rounded-xl border border-border bg-panel p-3 text-left shadow-[0_1px_1px_rgb(0_0_0/0.04)] hover:bg-hover'

export function HomeView({ pane }: { pane: Pane }) {
  const home = useApp((s) => s.info!.home)
  const short = (path: string) => show(path === home || path.startsWith(`${home}/`) ? `~${path.slice(home.length)}` : path)
  const places = useApp((s) => s.places)
  const recents = useApp((s) => s.settings.recents)
  const favorites = useApp((s) => s.settings.favorites)
  const folders = [
    ...places.folders.filter((p) => p.path).map((p) => ({ name: p.name === 'Home' ? 'Home folder' : p.name, path: p.path!, icon: p.icon === 'home' ? 'folder' : p.icon })),
    ...favorites.map((path) => ({ name: show(basename(path)), path, icon: 'pin' })),
  ]
  return (
    <div data-doc-focus tabIndex={0} className="h-full overflow-y-auto px-6 py-5 outline-none">
      <h2 className="mb-2 text-[13px] font-semibold text-text-2">Folders</h2>
      <div className="grid grid-cols-[repeat(auto-fill,minmax(190px,1fr))] gap-2">
        {folders.map((f) => {
          const Icon = PLACE_ICONS[f.icon] ?? PLACE_ICONS.folder
          return (
            <button key={f.path} data-drop={f.path} className={card} onClick={() => navigate(pane.id, f.path)} onAuxClick={(e) => e.button === 1 && addTab(f.path, true)}>
              <Icon className="size-6 shrink-0 text-accent" strokeWidth={1.6} />
              <span className="min-w-0">
                <span className="block truncate font-medium">{f.name}</span>
                <span className="block truncate text-[11.5px] text-text-3">{short(parent(f.path))}</span>
              </span>
            </button>
          )
        })}
      </div>
      <h2 className="mb-2 mt-6 text-[13px] font-semibold text-text-2">Drives</h2>
      <div className="grid grid-cols-[repeat(auto-fill,minmax(240px,1fr))] gap-2">
        {[...places.drives, ...places.network].map((d) => {
          const Icon = PLACE_ICONS[d.icon] ?? PLACE_ICONS.disk
          const used = d.total ? 1 - d.free / d.total : 0
          return (
            <button
              key={d.id || d.name}
              className={card}
              onClick={() => void (async () => {
                const path = d.path ?? (await attempt(() => api.mount(d.id)))
                if (path) navigate(pane.id, path)
                void loadPlaces()
              })()}
            >
              <Icon className="size-7 shrink-0 text-accent" strokeWidth={1.5} />
              <span className="min-w-0 flex-1">
                <span className="block truncate font-medium">{d.name}</span>
                {d.total > 0 ? (
                  <>
                    <span className="mt-1 block h-1.5 overflow-hidden rounded-full bg-hover">
                      <span className="block h-full rounded-full" style={{ width: `${used * 100}%`, background: used > 0.9 ? 'var(--danger)' : 'var(--accent)' }} />
                    </span>
                    <span className="mt-0.5 block text-[11.5px] text-text-3">{size(d.free)} free of {size(d.total)}</span>
                  </>
                ) : (
                  <span className="block text-[11.5px] text-text-3">{d.can_mount ? 'Not mounted' : ''}</span>
                )}
              </span>
            </button>
          )
        })}
      </div>
      {recents.length > 0 && (
        <>
          <div className="mb-2 mt-6 flex items-center justify-between">
            <h2 className="text-[13px] font-semibold text-text-2">Recent files</h2>
            <button className="rounded px-2 text-[12px] text-text-3 hover:bg-hover" onClick={() => saveSettings({ recents: [] })}>Clear</button>
          </div>
          <ul>
            {recents.map((path) => {
              const item = toItem(parent(path), [basename(path), 0, 0, 0])
              return (
                <li key={path}>
                  <button className="flex w-full items-center gap-3 rounded-md px-2 py-1.5 text-left hover:bg-hover" onDoubleClick={() => void open(item, currentPane())} onKeyDown={(e) => e.key === 'Enter' && void open(item, currentPane())}>
                    <KindIcon item={item} className="size-4" />
                    <span className="truncate">{show(item.name)}</span>
                    <span className="ml-auto max-w-[50%] truncate text-[12px] text-text-3">{short(parent(path))}</span>
                  </button>
                </li>
              )
            })}
          </ul>
        </>
      )}
    </div>
  )
}
