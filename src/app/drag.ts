// Dragging inside the window is done with pointer events; leaving the window hands the files to
// the desktop. Drops from other applications arrive from the backend.
import { api } from '../lib/ipc'
import { TRASH, driveOf, inArchive, isReal, parent } from '../lib/files'
import { archiveOf, extract, pin, startJob, trash, transfer } from './actions'
import { get, selectTab, set } from './store'

/** Where something could be dropped: the nearest element saying so. `favorites` pins. */
export function dropTarget(x: number, y: number): string | null {
  const el = document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-drop]')
  return el?.dataset.drop ?? null
}

const mounts = () => [...get().places.drives, ...get().places.network].flatMap((d) => (d.path ? [d.path] : []))

/** Copy between drives, move within one; Ctrl always copies. */
const copies = (source: string, dest: string, ctrl: boolean) => ctrl || driveOf(source, mounts()) !== driveOf(dest, mounts())

export function drop(paths: string[], target: string, copy: boolean) {
  if (!paths.length) return
  if (target === 'favorites') return paths.filter(isReal).forEach(pin)
  if (inArchive(paths[0])) {
    if (!isReal(target)) return
    const archive = archiveOf(paths[0])
    return void extract(archive, paths.map((p) => p.slice(archive.length + 2)), target)
  }
  if (target === TRASH) return void startJob({ kind: 'trash', sources: paths }, 'Moving to the trash', 'Moved to the trash')
  // Dropped where it already is, or a folder onto itself.
  const moving = paths.filter((p) => p !== target && (copy || parent(p) !== target))
  if (!isReal(target) || !moving.length) return
  void transfer(copy ? 'copy' : 'move', moving, target)
}

/** Follows a press on an item; a few pixels of movement make it a drag. */
export function startDrag(event: React.PointerEvent, paths: () => string[]) {
  if (event.button !== 0) return
  const from = { x: event.clientX, y: event.clientY }
  let dragged: string[] | null = null
  let hover: ReturnType<typeof setTimeout> | undefined
  let hovering: number | null = null

  const end = () => {
    window.removeEventListener('pointermove', move)
    window.removeEventListener('pointerup', up)
    window.removeEventListener('keydown', key, true)
    clearTimeout(hover)
    set({ drag: null })
  }
  const move = (e: PointerEvent) => {
    if (!dragged) {
      if (Math.hypot(e.clientX - from.x, e.clientY - from.y) < 6) return
      dragged = paths()
      if (!dragged.length) return end()
    }
    if (e.clientX < 0 || e.clientY < 0 || e.clientX >= window.innerWidth || e.clientY >= window.innerHeight) {
      const real = dragged.filter(isReal)
      end()
      if (real.length) void api.dragOut(real).catch(() => {})
      return
    }
    // Resting on a tab switches to it, to drop somewhere inside.
    const tab = Number(document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>('[data-tab]')?.dataset.tab) || null
    if (tab !== hovering) {
      hovering = tab
      clearTimeout(hover)
      if (tab && tab !== get().tab) hover = setTimeout(() => selectTab(tab), 600)
    }
    const over = dropTarget(e.clientX, e.clientY)
    set({ drag: { paths: dragged, x: e.clientX, y: e.clientY, over, copy: !!over && isReal(over) && copies(dragged[0], over, e.ctrlKey) } })
  }
  const up = (e: PointerEvent) => {
    const drag = get().drag
    end()
    if (!drag) return
    const target = dropTarget(e.clientX, e.clientY)
    if (!target) return
    if (target === TRASH && !inArchive(drag.paths[0])) return void trash()
    drop(drag.paths, target, isReal(target) && copies(drag.paths[0], target, e.ctrlKey))
  }
  const key = (e: KeyboardEvent) => e.key === 'Escape' && (e.stopPropagation(), end())
  window.addEventListener('pointermove', move)
  window.addEventListener('pointerup', up)
  window.addEventListener('keydown', key, true)
}
