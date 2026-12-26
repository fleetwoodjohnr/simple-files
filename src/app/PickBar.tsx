// The window as another program's Open or Save dialog: its title bar, and a bar for the answer.
import { useEffect, useRef, useState } from 'react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { X } from 'lucide-react'
import type { Pick } from '../lib/ipc'
import { isReal, show } from '../lib/files'
import { Btn, IconBtn, cx, inputCls } from '../ui'
import { accept, cancelPick, selection } from './actions'
import { set, useApp, type Pane } from './store'

const TITLES: Record<Pick['mode'], [string, string]> = {
  open: ['Open', 'Open'],
  folder: ['Choose a folder', 'Select'],
  save: ['Save', 'Save'],
  'save-files': ['Choose a folder to save in', 'Save here'],
}

export const pickTitle = (pick: Pick) => pick.title || TITLES[pick.mode][0]

export function PickHeader({ pick }: { pick: Pick }) {
  const system = useApp((s) => s.info?.config.system_titlebar)
  return (
    <header data-tauri-drag-region className="flex h-10 shrink-0 items-center gap-2 bg-workspace pl-4 pr-1.5">
      <h1 data-tauri-drag-region className="min-w-0 truncate text-[13px] font-semibold">{pickTitle(pick)}</h1>
      {pick.app && <span data-tauri-drag-region className="shrink-0 text-[12px] text-text-3">for {pick.app}</span>}
      <div data-tauri-drag-region className="h-full flex-1" />
      {!system && (
        <IconBtn label="Close window" tip={false} className="hover:bg-danger-strong hover:text-white" onClick={() => void getCurrentWindow().close()}>
          <X className="size-4" />
        </IconBtn>
      )}
    </header>
  )
}

const select = 'h-8 max-w-64 rounded-lg border border-border bg-panel px-2 text-[12.5px]'

function Name() {
  const name = useApp((s) => s.pickName)
  const input = useRef<HTMLInputElement>(null)
  useEffect(() => {
    // The name without its extension, ready to type over.
    const dot = name.lastIndexOf('.')
    input.current?.focus()
    input.current?.setSelectionRange(0, dot > 0 ? dot : name.length)
  }, []) // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <label className="flex items-center gap-3">
      <span className="text-text-2">Name</span>
      <input
        ref={input}
        aria-label="File name"
        spellCheck={false}
        value={show(name)}
        onChange={(e) => set({ pickName: e.target.value })}
        onKeyDown={(e) => {
          if (e.key === 'Enter') void accept()
          if (e.key === 'Escape') void cancelPick()
        }}
        className={cx(inputCls, 'select-text')}
      />
    </label>
  )
}

export function PickBar({ pick, pane }: { pick: Pick; pane: Pane }) {
  const at = useApp((s) => s.pickFilter)
  const name = useApp((s) => s.pickName)
  const extras = useApp((s) => s.pickExtras)
  // Selected items are looked up in the listing.
  useApp((s) => s.listings[pane.id])
  const [busy, setBusy] = useState(false)
  const chosen = selection(pane)
  const here = isReal(pane.path) && !pane.search
  const folders = pick.mode === 'folder' || pick.mode === 'save-files'
  const picked = chosen.filter((i) => i.dir === folders)

  // Clicking a file takes its name over.
  const file = pick.mode === 'save' && chosen.length === 1 && !chosen[0].dir ? chosen[0].name : null
  useEffect(() => {
    if (file) set({ pickName: file })
  }, [file])

  const ready = pick.mode === 'save' ? here && !!name : chosen.length ? true : folders && here
  const says = folders
    ? picked.length > 1 ? `${picked.length} folders` : picked.length || here ? show(picked[0]?.path ?? pane.path) : ''
    : pick.mode === 'open' && picked.length > 1 ? `${picked.length} files` : ''
  return (
    <footer className="shrink-0 space-y-2 border-t border-border bg-panel-2 px-4 py-3 text-[13px]">
      {pick.mode === 'save' && <Name />}
      <div className="flex flex-wrap items-center gap-3">
        {pick.filters.length > 0 && !folders && (
          <select aria-label="Kinds of files" className={select} value={at} onChange={(e) => set({ pickFilter: Number(e.target.value) })}>
            {pick.filters.map((f, i) => <option key={i} value={i}>{f.name || 'Files'}</option>)}
            <option value={-1}>All files</option>
          </select>
        )}
        {pick.extras.map((e) => {
          const change = (value: string) => set({ pickExtras: { ...extras, [e.id]: value } })
          return e.options.length ? (
            <label key={e.id} className="flex items-center gap-2">
              {e.label}
              <select className={select} value={extras[e.id] ?? e.value} onChange={(ev) => change(ev.target.value)}>
                {e.options.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
              </select>
            </label>
          ) : (
            <label key={e.id} className="flex items-center gap-2">
              <input type="checkbox" checked={(extras[e.id] ?? e.value) === 'true'} onChange={(ev) => change(String(ev.target.checked))} />
              {e.label}
            </label>
          )
        })}
        <span aria-live="polite" className="min-w-0 flex-1 truncate text-right text-[12px] text-text-3">{says}</span>
        <Btn onClick={() => void cancelPick()}>Cancel</Btn>
        <Btn variant="primary" disabled={!ready || busy} onClick={() => { setBusy(true); void accept().finally(() => setBusy(false)) }}>
          {pick.accept || TITLES[pick.mode][1]}
        </Btn>
      </div>
    </footer>
  )
}
