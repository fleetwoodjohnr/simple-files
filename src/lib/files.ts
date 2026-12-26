// Pure logic about names, paths, sorting and renaming. No window, no IPC: it is all unit tested.
//
// A location is one of:  /a/path   an absolute path (encoded, see core/paths.rs)
//                        /x.zip\0/inner   a folder inside an archive
//                        home:   trash:

export const ARCHIVE = '\0/'
export const HOME = 'home:'
export const TRASH = 'trash:'

export const DIR = 1
export const LINK = 2
export const EXEC = 4
export const BROKEN = 8

export interface Item {
  /** Unique within a listing: the full path, or the trash entry's id. */
  key: string
  name: string
  path: string
  dir: boolean
  link: boolean
  broken: boolean
  size: number
  mtime: number
  /** Trash: where it was. Search: the matching line. */
  from?: string
  line?: string
}

/** A name or path as people read it: bytes that are not UTF-8 show as �. */
export const show = (text: string) => text.replace(/\0[0-9a-f]{2}/g, '\ufffd').replace(/\0\//g, '/')

export const isReal = (path: string) => path.startsWith('/') && !path.includes(ARCHIVE)
export const inArchive = (path: string) => path.includes(ARCHIVE)

export const join = (dir: string, name: string) => {
  if (dir.endsWith(ARCHIVE)) return dir + name
  return dir.endsWith('/') ? dir + name : `${dir}/${name}`
}

export function basename(path: string): string {
  if (path === HOME) return 'Home'
  if (path === TRASH) return 'Trash'
  if (path.endsWith(ARCHIVE)) return basename(path.slice(0, -ARCHIVE.length))
  const at = path.lastIndexOf('/')
  return path.slice(at + 1) || '/'
}

export function parent(path: string): string {
  if (path === HOME || path === TRASH || path === '/') return path
  // The top of an archive: out to the folder that holds it.
  if (path.endsWith(ARCHIVE)) return parent(path.slice(0, -ARCHIVE.length))
  const at = path.indexOf(ARCHIVE)
  if (at >= 0) {
    const inner = path.slice(at + ARCHIVE.length)
    const cut = inner.lastIndexOf('/')
    return path.slice(0, at + ARCHIVE.length) + (cut < 0 ? '' : inner.slice(0, cut))
  }
  return path.slice(0, path.lastIndexOf('/')) || '/'
}

/** Each step from the top down, for the breadcrumb bar. */
/** `roots` are drives and servers, shown by name instead of where they happen to be mounted. */
export function crumbs(path: string, home: string, roots: { name: string; path: string | null }[] = []): { label: string; path: string }[] {
  if (path === HOME || path === TRASH) return [{ label: basename(path), path }]
  const out: { label: string; path: string }[] = []
  let at = path
  for (;;) {
    out.unshift({ label: show(basename(at)), path: at })
    if (at === home) {
      out[0].label = 'Home'
      return out
    }
    const root = roots.find((r) => r.path === at && at !== '/')
    if (root) {
      out[0].label = root.name
      return out
    }
    const up = parent(at)
    if (up === at) return out
    at = up
  }
}

/** Whether a name fits one of the patterns (`*.png`, `photo-?.[jJ]pg`). Upper and lower case are the same. */
export function globs(patterns: string[]): (name: string) => boolean {
  // Most patterns are `*.ext`, and there can be hundreds.
  const endings = new Set<string>()
  const others: ((c: string) => boolean)[][] = []
  const any = () => true
  for (const pattern of patterns.map((p) => p.toLowerCase())) {
    if (/^\*\.[^*?[]+$/.test(pattern)) {
      endings.add(pattern.slice(1))
      continue
    }
    others.push((pattern.match(/\[[!^]?[^\]]+\]|[^]/g) ?? []).map((part) => {
      if (part === '*') return any
      if (part === '?') return (c) => c !== ''
      const set = /^\[([!^]?)(.+)\]$/.exec(part)
      if (!set) return (c) => c === part
      const [, not, chars] = set
      const inside = (c: string) => [...chars.matchAll(/(.)-(.)|(.)/g)].some(([, from, to, one]) => (one ? c === one : c >= from && c <= to))
      return (c) => c !== '' && inside(c) === !not
    }))
  }
  // Goes back only to the last star, so that no pattern can take long.
  const fits = (parts: ((c: string) => boolean)[], name: string) => {
    let [p, n, star, from] = [0, 0, -1, 0]
    while (n < name.length) {
      if (parts[p] === any) [star, from] = [p++, n]
      else if (parts[p]?.(name[n])) [p, n] = [p + 1, n + 1]
      else if (star >= 0) [p, n] = [star + 1, ++from]
      else return false
    }
    while (parts[p] === any) p++
    return p === parts.length
  }
  return (name) => {
    const low = name.toLowerCase()
    for (let at = low.indexOf('.'); at >= 0; at = low.indexOf('.', at + 1)) if (endings.has(low.slice(at))) return true
    return others.some((parts) => fits(parts, low))
  }
}

const ARCHIVES = ['.zip', '.jar', '.tar', '.tar.gz', '.tgz', '.tar.bz2', '.tbz2', '.tar.xz', '.txz', '.tar.zst', '.tzst', '.7z', '.rar']
export const isArchive = (name: string) => ARCHIVES.some((s) => name.toLowerCase().endsWith(s) && name.length > s.length)

export const extension = (name: string) => {
  const at = name.lastIndexOf('.')
  return at > 0 ? name.slice(at + 1).toLowerCase() : ''
}

export type Kind = 'folder' | 'image' | 'video' | 'audio' | 'pdf' | 'document' | 'sheet' | 'slides' | 'archive' | 'code' | 'text' | 'program' | 'file'

const KINDS: Partial<Record<Kind, string>> = {
  image: 'png jpg jpeg gif webp bmp tif tiff svg avif heic ico raw cr2 nef arw dng',
  video: 'mp4 mkv webm mov avi m4v wmv flv mpg mpeg ogv 3gp',
  audio: 'mp3 flac wav ogg oga opus m4a aac wma aiff mid',
  pdf: 'pdf',
  document: 'doc docx odt rtf epub',
  sheet: 'xls xlsx ods csv tsv',
  slides: 'ppt pptx odp',
  code: 'js jsx ts tsx py rs go c h cpp hpp java kt swift rb php sh bash zsh fish lua sql html css scss json yaml yml toml xml ini conf vue svelte zig nix',
  text: 'txt md markdown log text',
  program: 'appimage desktop exe bin run deb rpm flatpak',
}
const BY_EXTENSION = new Map(Object.entries(KINDS).flatMap(([kind, list]) => list!.split(' ').map((e) => [e, kind as Kind])))

export function kindOf(item: { name: string; dir: boolean }): Kind {
  if (item.dir) return 'folder'
  if (isArchive(item.name)) return 'archive'
  return BY_EXTENSION.get(extension(item.name)) ?? 'file'
}

const LABELS: Record<Kind, string> = {
  folder: 'Folder', image: 'Image', video: 'Video', audio: 'Audio', pdf: 'PDF document', document: 'Document', sheet: 'Spreadsheet',
  slides: 'Presentation', archive: 'Archive', code: 'Source code', text: 'Text', program: 'Program', file: 'File',
}

export function typeLabel(item: Item): string {
  const kind = kindOf(item)
  const ext = item.dir ? '' : extension(item.name)
  const label = kind === 'file' && ext ? `${ext.toUpperCase()} file` : LABELS[kind]
  return item.link ? `Link to ${label.toLowerCase()}` : label
}

export function size(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`
  const units = ['kB', 'MB', 'GB', 'TB', 'PB']
  let n = bytes
  let i = -1
  do {
    n /= 1000
    i++
  } while (n >= 999.5 && i < units.length - 1)
  return `${n < 10 ? n.toFixed(1) : Math.round(n)} ${units[i]}`
}

const dayFormat = new Intl.DateTimeFormat(undefined, { year: 'numeric', month: 'short', day: 'numeric' })
const timeFormat = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' })

export function date(ms: number, now = Date.now()): string {
  if (!ms) return ''
  const sameDay = new Date(ms).toDateString() === new Date(now).toDateString()
  return sameDay ? `Today, ${timeFormat.format(ms)}` : `${dayFormat.format(ms)}, ${timeFormat.format(ms)}`
}

export type SortKey = 'name' | 'mtime' | 'type' | 'size' | 'from'
export type GroupKey = 'none' | 'type' | 'mtime' | 'size' | 'name'
export interface Sort {
  key: SortKey
  desc: boolean
}

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' })
export const compareNames = (a: string, b: string) => collator.compare(a, b)

/** Folders first, then by the chosen column, then by name. */
export function sortItems(items: Item[], sort: Sort): Item[] {
  const sign = sort.desc ? -1 : 1
  const by: Record<SortKey, (a: Item, b: Item) => number> = {
    name: () => 0,
    mtime: (a, b) => a.mtime - b.mtime,
    size: (a, b) => a.size - b.size,
    type: (a, b) => collator.compare(typeLabel(a), typeLabel(b)),
    from: (a, b) => collator.compare(a.from ?? '', b.from ?? ''),
  }
  const column = by[sort.key]
  return [...items].sort((a, b) => Number(b.dir) - Number(a.dir) || sign * (column(a, b) || collator.compare(a.name, b.name)))
}

/** The heading an item goes under. */
export function groupOf(item: Item, group: GroupKey, now = Date.now()): string {
  switch (group) {
    case 'type':
      return LABELS[kindOf(item)]
    case 'name':
      return /^\p{L}/u.test(item.name) ? item.name[0].toUpperCase() : '#'
    case 'size': {
      if (item.dir) return 'Folders'
      if (item.size < 100_000) return 'Small (under 100 kB)'
      if (item.size < 10_000_000) return 'Medium (under 10 MB)'
      if (item.size < 1_000_000_000) return 'Large (under 1 GB)'
      return 'Huge'
    }
    case 'mtime': {
      const midnight = new Date(now).setHours(0, 0, 0, 0)
      if (item.mtime >= midnight) return 'Today'
      if (item.mtime >= midnight - 86_400_000) return 'Yesterday'
      if (item.mtime >= midnight - 6 * 86_400_000) return 'This week'
      if (item.mtime >= midnight - 30 * 86_400_000) return 'This month'
      return String(new Date(item.mtime).getFullYear())
    }
    default:
      return ''
  }
}

/** Items that stay together under one heading, in the order headings first appear. */
export function grouped(items: Item[], group: GroupKey): { label: string; items: Item[] }[] {
  if (group === 'none') return [{ label: '', items }]
  const groups = new Map<string, Item[]>()
  for (const item of items) {
    const label = groupOf(item, group)
    const list = groups.get(label)
    if (list) list.push(item)
    else groups.set(label, [item])
  }
  return [...groups].map(([label, list]) => ({ label, items: list }))
}

export interface RenameRule {
  /** `{name}` is the old name without its extension, `{n}` a counter, `{date}` the modified day. */
  template: string
  find: string
  replace: string
  start: number
  digits: number
  regex: boolean
}

/** New names for a selection; the extension is kept. */
export function renamePlan(items: Pick<Item, 'name' | 'dir' | 'mtime'>[], rule: RenameRule): string[] {
  let pattern: RegExp | null = null
  if (rule.find && rule.regex) {
    try {
      pattern = new RegExp(rule.find, 'g')
    } catch {
      return items.map((i) => i.name)
    }
  }
  return items.map((item, index) => {
    const dot = item.dir ? -1 : item.name.lastIndexOf('.')
    const stem = dot > 0 ? item.name.slice(0, dot) : item.name
    const ext = dot > 0 ? item.name.slice(dot) : ''
    let next = pattern ? stem.replace(pattern, rule.replace) : rule.find ? stem.split(rule.find).join(rule.replace) : stem
    const day = new Date(item.mtime)
    const iso = `${day.getFullYear()}-${String(day.getMonth() + 1).padStart(2, '0')}-${String(day.getDate()).padStart(2, '0')}`
    next = rule.template
      .replaceAll('{name}', () => next)
      .replaceAll('{n}', String(rule.start + index).padStart(rule.digits, '0'))
      .replaceAll('{date}', iso)
    return next ? next + ext : item.name
  })
}

/** Which names differ between two folders, for compare in split view. */
export function compareFolders(here: Item[], there: Item[]): Map<string, 'only' | 'differs'> {
  const other = new Map(there.map((i) => [i.name, i]))
  const out = new Map<string, 'only' | 'differs'>()
  for (const item of here) {
    const match = other.get(item.name)
    if (!match) out.set(item.key, 'only')
    // Two seconds: the resolution of FAT times.
    else if (match.dir !== item.dir || (!item.dir && (match.size !== item.size || Math.abs(match.mtime - item.mtime) > 2000))) out.set(item.key, 'differs')
  }
  return out
}

/** The mounted drive a path is on, for "drag copies between drives, moves within one". */
export function driveOf(path: string, mounts: string[]): string {
  return mounts.filter((m) => path === m || path.startsWith(m.endsWith('/') ? m : `${m}/`)).sort((a, b) => b.length - a.length)[0] ?? '/'
}
