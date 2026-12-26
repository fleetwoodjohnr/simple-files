import { useEffect, useMemo, useState } from 'react'
import { api, errorMessage, type DefaultManager, type Handler, type Properties } from '../lib/ipc'
import { basename, date, isReal, join, parent, renamePlan, show, size, type Item, type RenameRule } from '../lib/files'
import { Btn, Field, Modal, Segmented, Switch, cx, inputCls } from '../ui'
import { ACCENTS } from './accents'
import { applyRename, startJob } from './actions'
import { allCommands, available, formatShortcut, runCommand } from './commands'
import { attempt, get, navigate, currentPane, saveSettings, set, toast, useApp, type Dialog } from './store'
import { applyAccent, applyTheme, type ThemePref } from './theme'
import { startUpdate } from './update'

const close = () => {
  set({ dialog: null })
  requestAnimationFrame(() => document.querySelector<HTMLElement>('[data-pane-active] [data-doc-focus]')?.focus())
}
const text = cx(inputCls, 'select-text')

function Confirm({ d }: { d: Extract<Dialog, { kind: 'confirm' }> }) {
  return (
    <Modal
      open
      onOpenChange={close}
      title={d.title}
      description={d.message}
      width={440}
      footer={
        <>
          <Btn onClick={close}>Cancel</Btn>
          <Btn
            autoFocus
            variant={d.danger ? 'danger' : 'primary'}
            onClick={() => {
              close()
              void d.run()
            }}
          >
            {d.action}
          </Btn>
        </>
      }
    />
  )
}

function Errors({ d }: { d: Extract<Dialog, { kind: 'errors' }> }) {
  return (
    <Modal open onOpenChange={close} title={d.title} footer={<Btn autoFocus variant="primary" onClick={close}>OK</Btn>}>
      <ul className="select-text space-y-1.5 text-[12.5px]">
        {d.errors.slice(0, 200).map(([path, why], i) => (
          <li key={i}>
            {path && <span className="font-medium">{show(basename(path))}: </span>}
            <span className="text-text-2">{why}</span>
          </li>
        ))}
      </ul>
      {d.errors.length > 200 && <p className="mt-2 text-text-3">and {d.errors.length - 200} more</p>}
    </Modal>
  )
}

const BITS = [
  ['Owner', 0o400, 0o200, 0o100],
  ['Group', 0o040, 0o020, 0o010],
  ['Others', 0o004, 0o002, 0o001],
] as const

function Props({ paths }: { paths: string[] }) {
  const [info, setInfo] = useState<Properties | null>(null)
  const [error, setError] = useState('')
  const [mode, setMode] = useState(0)
  useEffect(() => {
    api.properties(paths).then((p) => {
      setInfo(p)
      setMode(p.mode)
    }, (e) => setError(errorMessage(e)))
  }, [paths])
  const one = paths.length === 1 ? paths[0] : null
  const apply = async (next: number) => {
    setMode(next)
    if (!(await attempt(() => api.setMode(one!, next).then(() => true)))) setMode(mode)
  }
  const row = (label: string, value: React.ReactNode) => (
    <>
      <dt className="text-text-3">{label}</dt>
      <dd className="select-text break-all">{value}</dd>
    </>
  )
  return (
    <Modal open onOpenChange={close} title={one ? show(basename(one)) : `${paths.length} items`} footer={<Btn autoFocus variant="primary" onClick={close}>Close</Btn>}>
      {!info ? (
        <p className="text-text-3">{error || 'Adding up…'}</p>
      ) : (
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 text-[12.5px]">
          {one && row('Location', show(parent(one)))}
          {row('Size', `${size(info.size)} (${info.size.toLocaleString()} bytes)`)}
          {(info.files > 1 || info.folders > 0) && row('Contains', `${info.files.toLocaleString()} files, ${info.folders.toLocaleString()} folders`)}
          {info.link_to && row('Link to', show(info.link_to))}
          {one && (
            <>
              {row('Modified', date(info.modified))}
              {row('Opened', date(info.accessed))}
              {row('Owner', `${info.owner} : ${info.group}`)}
              {!info.link_to && (
                <>
                  <dt className="text-text-3">Permissions</dt>
                  <dd>
                    <table className="text-center">
                      <thead className="text-text-3">
                        <tr><th /><th className="px-2 font-normal">Read</th><th className="px-2 font-normal">Write</th><th className="px-2 font-normal">Run / enter</th></tr>
                      </thead>
                      <tbody>
                        {BITS.map(([who, ...bits]) => (
                          <tr key={who}>
                            <th className="pr-2 text-left font-normal">{who}</th>
                            {bits.map((bit, i) => (
                              <td key={bit}>
                                <input type="checkbox" aria-label={`${who} ${['read', 'write', 'run'][i]}`} disabled={!info.mine} checked={!!(mode & bit)} onChange={() => void apply(mode ^ bit)} />
                              </td>
                            ))}
                          </tr>
                        ))}
                      </tbody>
                    </table>
                    <span className="font-mono text-text-3">{mode.toString(8).padStart(3, '0')}</span>
                  </dd>
                </>
              )}
            </>
          )}
        </dl>
      )}
    </Modal>
  )
}

function BatchRename({ items }: { items: Item[] }) {
  const [rule, setRule] = useState<RenameRule>({ template: '{name}', find: '', replace: '', start: 1, digits: 1, regex: false })
  const names = useMemo(() => renamePlan(items, rule), [items, rule])
  const changed = items.map((item, i): [string, string] => [item.path, names[i]]).filter(([path, name]) => basename(path) !== name)
  const clash = new Set(names.map((n, i) => `${parent(items[i].path)}/${n}`)).size < names.length
  const bad = names.some((n) => n.includes('/') || n === '.' || n === '..')
  const field = (label: string, key: 'template' | 'find' | 'replace', hint?: string) => (
    <Field label={label} hint={hint}>
      <input className={text} spellCheck={false} value={rule[key]} onChange={(e) => setRule({ ...rule, [key]: e.target.value })} />
    </Field>
  )
  const number = (label: string, key: 'start' | 'digits', min: number) => (
    <Field label={label}>
      <input type="number" min={min} className={text} value={rule[key]} onChange={(e) => setRule({ ...rule, [key]: Math.max(min, Number(e.target.value) || min) })} />
    </Field>
  )
  return (
    <Modal
      open
      onOpenChange={close}
      title={`Rename ${items.length} items`}
      width={600}
      footer={
        <>
          {(clash || bad) && <span role="alert" className="mr-auto text-[12px] text-danger">{bad ? 'Names can’t contain “/”.' : 'Two items would get the same name.'}</span>}
          <Btn onClick={close}>Cancel</Btn>
          <Btn
            variant="primary"
            disabled={clash || bad || !changed.length}
            onClick={() => {
              close()
              void applyRename(changed)
            }}
          >
            Rename {changed.length}
          </Btn>
        </>
      }
    >
      <div className="space-y-2">
        {field('New name', 'template', '{name} is the old name, {n} a number, {date} the day it was changed. Extensions are kept.')}
        <div className="grid grid-cols-2 gap-2">
          {field('Find in the old name', 'find')}
          {field('Replace with', 'replace')}
          {number('Number from', 'start', 0)}
          {number('Digits', 'digits', 1)}
        </div>
        <label className="flex items-center gap-2 text-[12.5px]">
          <input type="checkbox" checked={rule.regex} onChange={(e) => setRule({ ...rule, regex: e.target.checked })} />
          Find is a regular expression
        </label>
        <ul className="max-h-44 overflow-y-auto rounded-lg border border-border p-2 text-[12px]">
          {items.slice(0, 100).map((item, i) => (
            <li key={item.key} className="grid grid-cols-2 gap-3">
              <span className="truncate text-text-3">{show(item.name)}</span>
              <span className={cx('truncate', names[i] !== item.name && 'font-medium')}>{show(names[i])}</span>
            </li>
          ))}
        </ul>
      </div>
    </Modal>
  )
}

function Compress({ d }: { d: Extract<Dialog, { kind: 'compress' }> }) {
  const [name, setName] = useState(d.name)
  const [format, setFormat] = useState<'.zip' | '.tar.gz' | '.tar.zst'>('.zip')
  const go = () => {
    close()
    void startJob({ kind: 'compress', sources: d.sources, dest: join(d.dir, name + format) }, `Compressing to ${show(name)}${format}`, `Created ${show(name)}${format}`)
  }
  return (
    <Modal open onOpenChange={close} title="Compress" width={440} footer={<><Btn onClick={close}>Cancel</Btn><Btn variant="primary" disabled={!name || name.includes('/')} onClick={go}>Create</Btn></>}>
      <div className="space-y-3">
        <Field label="Name">
          <input autoFocus className={text} value={name} onChange={(e) => setName(e.target.value)} onKeyDown={(e) => e.key === 'Enter' && name && !name.includes('/') && go()} />
        </Field>
        <Segmented label="Format" value={format} onChange={setFormat} options={[{ value: '.zip', label: 'Zip' }, { value: '.tar.gz', label: 'tar.gz' }, { value: '.tar.zst', label: 'tar.zst' }]} />
      </div>
    </Modal>
  )
}

function OpenWith({ paths }: { paths: string[] }) {
  const [apps, setApps] = useState<Handler[] | null>(null)
  useEffect(() => {
    api.openWithList(paths[0]).then(setApps, (e) => {
      toast(errorMessage(e))
      close()
    })
  }, [paths])
  const [filter, setFilter] = useState('')
  const shown = apps?.filter((a) => a.name.toLowerCase().includes(filter.toLowerCase())) ?? []
  return (
    <Modal open onOpenChange={close} title="Open with" width={420}>
      <input autoFocus aria-label="Find an application" placeholder="Find an application" className={text} value={filter} onChange={(e) => setFilter(e.target.value)} />
      <ul className="mt-2 max-h-80 overflow-y-auto">
        {shown.map((a, i) => (
          <li key={a.id}>
            {(i === 0 || a.suggested !== shown[i - 1].suggested) && <p className="px-2 pb-1 pt-2 text-[11px] font-semibold uppercase tracking-wide text-text-3">{a.suggested ? 'Suggested' : 'Other'}</p>}
            <button
              className="w-full rounded-md px-2 py-1.5 text-left hover:bg-hover"
              onClick={() => {
                close()
                void attempt(() => api.openWith(a.id, paths))
              }}
            >
              {a.name}
            </button>
          </li>
        ))}
      </ul>
      {apps && !shown.length && <p className="py-3 text-center text-text-3">No applications found</p>}
    </Modal>
  )
}

function Connect() {
  const servers = useApp((s) => s.settings.servers)
  const [url, setUrl] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const go = async (address: string) => {
    setBusy(true)
    setError('')
    try {
      const path = await api.connect(address)
      // A password typed into the address is not kept.
      const clean = address.replace(/^([a-z]+:\/\/[^/@:]*):[^/@]*@/i, '$1@')
      saveSettings({ servers: [clean, ...get().settings.servers.filter((s) => s !== clean)].slice(0, 10) })
      close()
      navigate(currentPane().id, path)
    } catch (e) {
      setError(errorMessage(e))
      setBusy(false)
    }
  }
  return (
    <Modal
      open
      onOpenChange={close}
      title="Connect to server"
      description="Windows shares (smb), SSH (sftp), FTP and WebDAV (dav, davs). Your desktop asks for the password and keeps it."
      footer={<><Btn onClick={close}>Cancel</Btn><Btn variant="primary" disabled={!url || busy} onClick={() => void go(url.trim())}>{busy ? 'Connecting…' : 'Connect'}</Btn></>}
    >
      <Field label="Server address">
        <input autoFocus spellCheck={false} placeholder="smb://server/share" className={text} value={url} onChange={(e) => setUrl(e.target.value)} onKeyDown={(e) => e.key === 'Enter' && url && !busy && void go(url.trim())} />
      </Field>
      {/^(ftp|dav):\/\//i.test(url) && <p className="mt-2 text-[12px] text-warn">This connection is not encrypted: your password and files can be read on the way. Use sftp, ftps or davs if the server offers them.</p>}
      {error && <p role="alert" className="mt-2 text-[12px] text-danger">{error}</p>}
      {servers.length > 0 && (
        <ul className="mt-3">
          {servers.map((s) => (
            <li key={s} className="flex items-center">
              <button className="min-w-0 flex-1 truncate rounded-md px-2 py-1 text-left hover:bg-hover" onClick={() => void go(s)}>{s}</button>
              <button className="rounded px-2 text-[12px] text-text-3 hover:bg-hover" onClick={() => saveSettings({ servers: servers.filter((x) => x !== s) })}>Forget</button>
            </li>
          ))}
        </ul>
      )}
    </Modal>
  )
}

function Option({ label, hint, checked, onChange }: { label: string; hint?: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <div className="flex items-center justify-between gap-6 py-1.5">
      <div>
        <p className="text-[13px]">{label}</p>
        {hint && <p className="text-[11.5px] text-text-3">{hint}</p>}
      </div>
      <Switch label={label} checked={checked} onChange={onChange} />
    </div>
  )
}

const Section = ({ children }: { children: string }) => <h3 className="pb-1 pt-4 text-[11px] font-semibold uppercase tracking-wide text-text-3">{children}</h3>

function SettingsDialog() {
  const settings = useApp((s) => s.settings)
  const theme = useApp((s) => s.theme)
  const accent = useApp((s) => s.accent)
  const info = useApp((s) => s.info!)
  const index = useApp((s) => s.index)
  const update = useApp((s) => s.update)
  const [checking, setChecking] = useState(false)
  const [manager, setManager] = useState<DefaultManager | null>(null)
  useEffect(() => void attempt(() => api.defaultManager().then(setManager)), [])
  const config = info.config
  const configure = async (change: Partial<typeof config>) => {
    const next = { ...config, ...change }
    set({ info: { ...info, config: next } })
    await attempt(() => api.setConfig(next))
    if (change.index !== undefined) set({ index: { ...get().index, enabled: change.index } })
  }
  return (
    <Modal open onOpenChange={close} title="Settings" width={520}>
      <Section>Appearance</Section>
      <div className="flex items-center justify-between py-1.5">
        <span>Theme</span>
        <Segmented<ThemePref> label="Theme" value={theme} onChange={applyTheme} options={[{ value: 'light', label: 'Light' }, { value: 'dark', label: 'Dark' }, { value: 'system', label: 'System' }]} />
      </div>
      <div className="flex items-center justify-between py-1.5">
        <span>Colour</span>
        <div className="flex gap-1.5">
          {ACCENTS.map((a) => (
            <button key={a.id} aria-label={a.label} aria-pressed={accent === a.id} onClick={() => applyAccent(a.id)} className={cx('size-6 rounded-full', accent === a.id && 'ring-2 ring-text ring-offset-2 ring-offset-elev')} style={{ background: a.color }} />
          ))}
        </div>
      </div>
      <div className="flex items-center justify-between py-1.5">
        <span>Size</span>
        <Segmented label="Interface size" value={String(settings.scale)} onChange={(v) => saveSettings({ scale: Number(v) })} options={['0.9', '1', '1.15', '1.3'].map((v) => ({ value: v, label: `${Math.round(Number(v) * 100)}%` }))} />
      </div>
      <Option label="System title bar" hint="Use your desktop's window frame above the tabs" checked={config.system_titlebar} onChange={(v) => void configure({ system_titlebar: v })} />

      <Section>Files</Section>
      <Option label="Show hidden files" checked={settings.hidden} onChange={(v) => saveSettings({ hidden: v })} />
      <Option label="Open with one click" checked={settings.singleClick} onChange={(v) => saveSettings({ singleClick: v })} />
      {manager && (
        <Option
          label="Default file manager"
          hint={manager.dialogs ? 'For folders, “Show in folder” and the Open and Save dialogs of other apps. Switching ends screen sharing.' : 'For folders and “Show in folder”. The Open and Save dialogs of other apps need the deb or rpm package.'}
          checked={manager.on}
          onChange={(on) => void attempt(() => api.setDefaultManager(on).then(setManager))}
        />
      )}

      <Section>Search</Section>
      <Option label="Index file names" hint={config.index ? (index.building ? 'Indexing…' : `${index.names.toLocaleString()} names, kept only on this computer`) : 'Needed to search the whole computer'} checked={config.index} onChange={(v) => void configure({ index: v })} />
      {config.index && (
        <>
          <Option label="Index hidden folders" checked={config.index_hidden} onChange={(v) => void configure({ index_hidden: v })} />
          <div className="py-1"><Btn size="sm" disabled={index.building} onClick={() => void api.indexRebuild()}>Rebuild now</Btn></div>
        </>
      )}

      <Section>Updates</Section>
      <Option label="Update automatically" hint="Checks GitHub once a day and downloads new versions" checked={config.updates} onChange={(v) => void configure({ updates: v })} />
      <div className="flex items-center justify-between gap-4 py-1.5">
        <span className="text-text-2">
          Version {info.version}
          {update?.version ? ` · ${update.version} ${update.state === 'restart' ? 'is installed' : 'is available'}` : update ? ' · up to date' : ''}
        </span>
        {update?.state === 'restart' || update?.state === 'install' ? (
          <Btn size="sm" variant="primary" onClick={() => void attempt(() => api.updateApply())}>Restart to update</Btn>
        ) : (
          <Btn size="sm" disabled={checking} onClick={() => { setChecking(true); void startUpdate(false).finally(() => setChecking(false)) }}>{checking ? 'Checking…' : 'Check now'}</Btn>
        )}
      </div>
      {update?.note && <p className="text-[12px] text-warn">{update.note}</p>}
      {update?.state === 'notify' && (
        <p className="select-text text-[12px] text-text-2">This copy can’t replace itself. Get the new version from github.com/fleetwoodjohnr/simple-files/releases.</p>
      )}
    </Modal>
  )
}

function Palette() {
  const [filter, setFilter] = useState('')
  const [at, setAt] = useState(0)
  const shown = allCommands().filter((c) => !/^tab-\d$/.test(c.id) && c.id !== 'palette' && available(c) && c.label.toLowerCase().includes(filter.toLowerCase()))
  const run = (id: string) => {
    close()
    void runCommand(id)
  }
  const bookmarks = get().settings.favorites.filter((f) => filter && isReal(f) && f.toLowerCase().includes(filter.toLowerCase()))
  return (
    <Modal open onOpenChange={close} title="Commands" width={520}>
      <input
        autoFocus
        aria-label="Find a command"
        placeholder="Type a command"
        className={text}
        value={filter}
        onChange={(e) => {
          setFilter(e.target.value)
          setAt(0)
        }}
        onKeyDown={(e) => {
          if (e.key === 'ArrowDown') setAt((i) => Math.min(i + 1, shown.length - 1))
          else if (e.key === 'ArrowUp') setAt((i) => Math.max(i - 1, 0))
          else if (e.key === 'Enter' && shown[at]) run(shown[at].id)
          else return
          e.preventDefault()
        }}
      />
      <ul className="mt-2 max-h-80 overflow-y-auto">
        {shown.map((c, i) => (
          <li key={c.id} ref={i === at ? (el) => el?.scrollIntoView({ block: 'nearest' }) : undefined}>
            <button onClick={() => run(c.id)} onPointerMove={() => setAt(i)} className={cx('flex w-full items-center justify-between rounded-md px-2 py-1.5 text-left', i === at && 'bg-accent-soft text-accent-ink')}>
              <span>{c.label}</span>
              <span className="text-[11.5px] text-text-3">{formatShortcut(c.keys)}</span>
            </button>
          </li>
        ))}
        {bookmarks.map((path) => (
          <li key={path}>
            <button className="w-full rounded-md px-2 py-1.5 text-left hover:bg-hover" onClick={() => { close(); navigate(currentPane().id, path) }}>Go to {show(path)}</button>
          </li>
        ))}
      </ul>
    </Modal>
  )
}

export function Dialogs() {
  const d = useApp((s) => s.dialog)
  switch (d?.kind) {
    case 'confirm':
      return <Confirm d={d} />
    case 'errors':
      return <Errors d={d} />
    case 'properties':
      return <Props paths={d.paths} />
    case 'batch-rename':
      return <BatchRename items={d.items} />
    case 'compress':
      return <Compress d={d} />
    case 'open-with':
      return <OpenWith paths={d.paths} />
    case 'connect':
      return <Connect />
    case 'settings':
      return <SettingsDialog />
    case 'palette':
      return <Palette />
    default:
      return null
  }
}
