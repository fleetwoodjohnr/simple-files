// Searching below the pane's folder, or the whole-computer index.
import { api, errorMessage } from '../lib/ipc'
import { findPane, get, hitItem, toast, updatePane, type Search } from './store'

let ids = 0

export function stopSearch(paneId: number) {
  const search = findPane(paneId)?.search
  if (!search) return
  if (search.running) void api.searchStop(search.id)
  updatePane(paneId, { search: null, selected: new Set() })
}

export async function runSearch(paneId: number, q: Pick<Search, 'text' | 'scope' | 'content' | 'kind' | 'after' | 'minSize'>) {
  const pane = findPane(paneId)
  if (!pane) return
  if (pane.search?.running) void api.searchStop(pane.search.id)
  const id = ++ids
  updatePane(paneId, { filter: '', selected: new Set(), cursor: null, search: { ...q, id, items: [], running: true, complete: true } })
  const current = () => findPane(paneId)?.search?.id === id
  const update = (change: (s: Search) => Partial<Search>) => current() && updatePane(paneId, (p) => ({ search: { ...p.search!, ...change(p.search!) } }))
  try {
    if (q.scope === 'computer') {
      const hits = await api.indexSearch(q.text, q.kind)
      update(() => ({ items: hits.map(hitItem), running: false }))
    } else {
      const query = { text: q.text, kind: q.kind, min_size: q.minSize, after: q.after, content: q.content, hidden: get().settings.hidden }
      const complete = await api.search(id, pane.path, query, (hits) => update((s) => ({ items: [...s.items, ...hits.map(hitItem)] })))
      update(() => ({ running: false, complete }))
    }
  } catch (e) {
    update(() => ({ running: false }))
    toast(errorMessage(e))
  }
}
