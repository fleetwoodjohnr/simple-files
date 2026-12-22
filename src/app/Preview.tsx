// The preview pane and the large preview (Space).
import { lazy, Suspense, useEffect, useState } from 'react'
import { api, errorMessage, type Preview } from '../lib/ipc'
import { TRASH, date, show, size, typeLabel, type Item } from '../lib/files'
import { mediaUrl, sfUrl, Thumb } from './views/icons'
import { currentPane, useApp } from './store'
import { selection } from './actions'

const Pdf = lazy(() => import('./previews/Pdf'))
const Code = lazy(() => import('./previews/Code'))
const Markdown = lazy(() => import('./previews/Markdown'))

export function Content({ item, full }: { item: Item; full: boolean }) {
  const [state, setState] = useState<{ key: string; preview?: Preview; error?: string }>({ key: '' })
  const key = `${item.path}\n${item.mtime}\n${full}`
  useEffect(() => {
    let current = true
    // Waits a moment, so that arrowing through a folder does not read every file.
    const timer = setTimeout(() => {
      api.preview(item.path, full).then(
        (preview) => current && setState({ key, preview }),
        (e) => current && setState({ key, error: errorMessage(e) }),
      )
    }, 80)
    return () => {
      current = false
      clearTimeout(timer)
    }
  }, [key]) // eslint-disable-line react-hooks/exhaustive-deps
  const note = (text: string) => (
    <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center text-text-3">
      <Thumb item={item} size={full ? 128 : 72} />
      <p>{text}</p>
    </div>
  )
  if (item.dir) return note('Folder')
  if (state.key !== key) return note('Loading…')
  if (state.error) return note(state.error)
  const p = state.preview!
  if (p.type === 'none') return note(p.reason)
  if (p.type === 'media') {
    const url = p.kind === 'video' || p.kind === 'audio' ? mediaUrl(p.path, item.mtime) : sfUrl('file', p.path, item.mtime)
    if (p.kind === 'image') return <img src={url} alt={show(item.name)} className="mx-auto h-full w-full object-contain p-2" />
    if (p.kind === 'video') return <video key={url} src={url} controls autoPlay={full} preload="metadata" className="h-full w-full bg-black object-contain" />
    if (p.kind === 'audio') {
      return (
        <div className="flex h-full flex-col items-center justify-center gap-4 p-4">
          <Thumb item={item} size={full ? 128 : 64} />
          <audio key={url} src={url} controls autoPlay={full} preload="metadata" className="w-full max-w-md" />
        </div>
      )
    }
    return (
      <Suspense fallback={note('Loading…')}>
        <Pdf url={url} pages={full ? 100 : 3} />
      </Suspense>
    )
  }
  const markdown = p.language === 'md' || p.language === 'markdown'
  return (
    <div className="h-full select-text overflow-auto p-4">
      <Suspense fallback={null}>{markdown ? <Markdown text={p.text} /> : <Code text={p.text} language={p.language} />}</Suspense>
      {p.cut && <p className="mt-3 text-[12px] text-text-3">Only the beginning is shown.</p>}
    </div>
  )
}

/** The one selected item of the active pane. */
function useSelected(): Item | null {
  const pane = useApp(currentPane)
  useApp((s) => s.listings[pane.id])
  if (pane.path === TRASH || pane.selected.size !== 1) return null
  return selection(pane)[0] ?? null
}

export function PreviewPane() {
  const item = useSelected()
  const count = useApp((s) => currentPane(s).selected.size)
  return (
    <aside aria-label="Preview" className="flex w-80 shrink-0 flex-col border-l border-border bg-panel">
      {item ? (
        <>
          <div className="min-h-0 flex-1"><Content item={item} full={false} /></div>
          <dl className="grid shrink-0 grid-cols-[auto_1fr] gap-x-3 gap-y-1 border-t border-border p-3 text-[12px]">
            <dt className="col-span-2 break-all text-[13px] font-semibold">{show(item.name)}</dt>
            <dt className="text-text-3">Type</dt><dd>{typeLabel(item)}</dd>
            {!item.dir && (<><dt className="text-text-3">Size</dt><dd>{size(item.size)}</dd></>)}
            <dt className="text-text-3">Modified</dt><dd>{date(item.mtime)}</dd>
          </dl>
        </>
      ) : (
        <p className="m-auto px-6 text-center text-text-3">{count > 1 ? `${count} items selected` : 'Select a file to preview it'}</p>
      )}
    </aside>
  )
}

export function QuickLook() {
  const open = useApp((s) => s.quick)
  const item = useSelected()
  if (!open || !item) return null
  const close = () => {
    useApp.setState({ quick: false })
    document.querySelector<HTMLElement>('[data-pane-active] [data-doc-focus]')?.focus()
  }
  return (
    <div className="fade-in fixed inset-0 z-[70] flex items-center justify-center bg-black/40 p-10" onPointerDown={(e) => e.target === e.currentTarget && close()}>
      <div
        role="dialog"
        aria-label={`Preview of ${show(item.name)}`}
        tabIndex={-1}
        ref={(el) => {
          if (el && !el.contains(document.activeElement)) el.focus()
        }}
        onKeyDown={(e) => {
          e.stopPropagation()
          if (e.key === 'Escape' || e.key === ' ') {
            e.preventDefault()
            close()
          }
          // Left and right step through the folder, unless they are seeking in a video.
          if ((e.key === 'ArrowRight' || e.key === 'ArrowLeft') && !(e.target instanceof HTMLMediaElement)) step(e.key === 'ArrowRight' ? 1 : -1)
        }}
        className="slide-up flex h-full w-full max-w-5xl flex-col overflow-hidden rounded-2xl border border-border bg-elev shadow-[var(--shadow-pop)] outline-none"
      >
        <header className="flex items-center gap-3 border-b border-border px-4 py-2">
          <span className="min-w-0 flex-1 truncate font-semibold">{show(item.name)}</span>
          <span className="text-[12px] text-text-3">{item.dir ? '' : size(item.size)}</span>
          <button className="rounded-md px-2 py-1 text-[12px] hover:bg-hover" onClick={close}>Close</button>
        </header>
        <div className="min-h-0 flex-1"><Content item={item} full /></div>
      </div>
    </div>
  )
}

function step(by: number) {
  const pane = currentPane()
  // The order on screen.
  const keys = [...document.querySelectorAll<HTMLElement>('[data-pane-active] [data-key]')].map((e) => e.dataset.key!)
  const at = keys.indexOf([...pane.selected][0])
  const next = keys[at + by]
  if (next) useApp.setState((s) => ({ tabs: s.tabs.map((t) => ({ ...t, panes: t.panes.map((p) => (p.id === pane.id ? { ...p, selected: new Set([next]), cursor: next, anchor: next } : p)) })) }))
}
