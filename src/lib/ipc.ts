// Every command the window may call, typed. src-tauri/build.rs holds the matching allow-list.

import { Channel, invoke } from '@tauri-apps/api/core'

export interface CmdError { code: string; message: string }
export const isCmdError = (e: unknown): e is CmdError => typeof e === 'object' && e !== null && 'code' in e && 'message' in e
export const errorMessage = (e: unknown) => (isCmdError(e) ? e.message : String(e))

/** name, flags, size, modified */
export type Entry = [string, number, number, number]
export interface Config { updates: boolean; index: boolean; index_hidden: boolean; system_titlebar: boolean }
/** A folder to show, with items selected in it. */
export interface Opening { folder: string; select: string[]; properties: boolean }
/** What another program wants chosen in this window. */
export interface Pick {
  mode: 'open' | 'folder' | 'save' | 'save-files'
  title: string
  app: string
  accept: string
  multiple: boolean
  name: string
  filters: { name: string; globs: string[] }[]
  filter: number
  /** Extra questions of the program's; without options it is a yes or no. */
  extras: { id: string; label: string; options: [string, string][]; value: string }[]
}
export interface Answer { paths: string[]; filter: number | null; extras: Record<string, string>; replace: boolean }
/** `dialogs`: other programs' file dialogs can come here too. */
export interface DefaultManager { on: boolean; dialogs: boolean }
export interface Startup { version: string; home: string; token: string; media_port: number; open: Opening[]; pick: Pick | null; main: boolean; config: Config }
export interface Space { free: number; total: number }
export interface Properties {
  size: number; files: number; folders: number; mode: number; uid: number; gid: number; owner: string; group: string
  accessed: number; modified: number; link_to: string | null; mine: boolean
}
export type Request =
  | { kind: 'copy' | 'move'; sources: string[]; dest: string }
  | { kind: 'delete' | 'trash'; sources: string[] }
  | { kind: 'extract'; archive: string; sources: string[]; dest: string }
  | { kind: 'compress'; sources: string[]; dest: string }
export interface Side { path: string; dir: boolean; size: number; mtime: number }
export interface Progress { done_bytes: number; total_bytes: number; done_items: number; total_items: number; current: string }
export type JobEvent =
  | ({ type: 'progress' } & Progress)
  | { type: 'conflict'; from: Side; to: Side; merge: boolean; mismatch: boolean }
  | { type: 'done'; errors: [string, string][]; skipped: number; cancelled: boolean; created: string[] }
export type Choice = 'replace' | 'keep-both' | 'skip'
export interface Trashed { id: string; name: string; from: string; deleted: number; dir: boolean; size: number }
export interface Query { text: string; kind: string; min_size: number; after: number; content: boolean; hidden: boolean }
export interface Hit { path: string; flags: number; size: number; mtime: number; line: string | null }
export interface IndexStatus { names: number; building: boolean; enabled: boolean }
export type Preview =
  | { type: 'media'; kind: 'image' | 'video' | 'audio' | 'pdf'; path: string }
  | { type: 'text'; text: string; language: string; cut: boolean }
  | { type: 'none'; reason: string }
export interface Handler { id: string; name: string; suggested: boolean }
export interface Place { id: string; name: string; path: string | null; icon: string; can_mount: boolean; can_unmount: boolean; free: number; total: number }
export interface Places { folders: Place[]; drives: Place[]; network: Place[] }
export interface UpdateStatus { version: string | null; state: 'none' | 'restart' | 'install' | 'notify'; note: string | null }

const call = <R>(command: string, args?: Record<string, unknown>) => invoke<R>(command, args)

export const api = {
  startup: () => call<Startup>('startup'),
  setConfig: (c: Config) => call<void>('set_config', { updates: c.updates, index: c.index, indexHidden: c.index_hidden, systemTitlebar: c.system_titlebar }),
  newWindow: (folders: string[]) => call<void>('new_window', { folders }),
  quit: () => call<void>('quit'),
  list: (path: string) => call<Entry[]>('list', { path }),
  space: (path: string) => call<Space>('space', { path }),
  properties: (pathsIn: string[]) => call<Properties>('properties', { pathsIn }),
  setMode: (path: string, mode: number) => call<void>('set_mode', { path, mode }),
  create: (dir: string, name: string, folder: boolean) => call<string>('create', { dir, name, folder }),
  link: (targets: string[], dir: string) => call<void>('link', { targets, dir }),
  rename: (items: [string, string][]) => call<void>('rename', { items }),
  undo: () => call<void>('undo'),
  redo: () => call<void>('redo'),
  opStart: (request: Request, onEvent: (e: JobEvent) => void) => {
    const events = new Channel<JobEvent>()
    events.onmessage = onEvent
    return call<number>('op_start', { request, events })
  },
  opAnswer: (id: number, choice: Choice | null, all: boolean) => call<void>('op_answer', { id, choice, all }),
  opControl: (id: number, action: 'pause' | 'resume' | 'cancel') => call<void>('op_control', { id, action }),
  trashList: () => call<Trashed[]>('trash_list'),
  trashRestore: (ids: string[]) => call<void>('trash_restore', { ids }),
  trashPurge: (ids: string[] | null) => call<void>('trash_purge', { ids }),
  search: (id: number, path: string, query: Query, onHits: (h: Hit[]) => void) => {
    const hits = new Channel<Hit[]>()
    hits.onmessage = onHits
    return call<boolean>('search_run', { id, path, query, hits })
  },
  searchStop: (id: number) => call<void>('search_stop', { id }),
  indexSearch: (text: string, kind: string) => call<Hit[]>('index_search', { text, kind }),
  indexStatus: () => call<IndexStatus>('index_status'),
  indexRebuild: () => call<void>('index_rebuild'),
  watch: (folders: string[]) => call<void>('watch', { folders }),
  preview: (path: string, full: boolean) => call<Preview>('preview', { path, full }),
  open: (path: string, run = false) => call<void>('open', { path, run }),
  openWithList: (path: string) => call<Handler[]>('open_with_list', { path }),
  openWith: (appId: string, pathsIn: string[]) => call<void>('open_with', { appId, pathsIn }),
  defaultManager: () => call<DefaultManager>('default_manager'),
  setDefaultManager: (on: boolean) => call<DefaultManager>('set_default_manager', { on }),
  pickAnswer: (answer: Answer | null) => call<void>('pick_answer', { answer }),
  places: () => call<Places>('places'),
  mount: (id: string) => call<string>('mount', { id }),
  unmount: (id: string) => call<void>('unmount', { id }),
  connect: (url: string) => call<string>('connect', { url }),
  clipboardWrite: (pathsIn: string[], cut: boolean) => call<void>('clipboard_write', { pathsIn, cut }),
  clipboardRead: () => call<{ paths: string[]; cut: boolean } | null>('clipboard_read'),
  dragOut: (pathsIn: string[]) => call<void>('drag_out', { pathsIn }),
  updateCheck: (automatic: boolean) => call<UpdateStatus | null>('update_check', { automatic }),
  updateApply: () => call<void>('update_apply'),
}
