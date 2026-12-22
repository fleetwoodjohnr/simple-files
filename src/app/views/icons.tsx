import { useState } from 'react'
import { File, FileArchive, FileCode, FileImage, FileSpreadsheet, FileText, FileType, Film, Folder, Link2, Music, Presentation, SquareTerminal } from 'lucide-react'
import { isReal, kindOf, type Item, type Kind } from '../../lib/files'
import { cx } from '../../ui'
import { get } from '../store'

const ICONS: Record<Kind, [typeof File, string]> = {
  folder: [Folder, 'var(--accent)'],
  image: [FileImage, '#d9485f'],
  video: [Film, '#8b5cf6'],
  audio: [Music, '#e0803a'],
  pdf: [FileType, '#d63a3a'],
  document: [FileText, '#3b82f6'],
  sheet: [FileSpreadsheet, '#1f9d63'],
  slides: [Presentation, '#d9771f'],
  archive: [FileArchive, '#a0855b'],
  code: [FileCode, '#0e8a8a'],
  text: [FileText, '#7b7b86'],
  program: [SquareTerminal, '#5b6b8c'],
  file: [File, '#8a8a94'],
}

export const sfUrl = (what: 'file' | 'thumb', path: string, version: number | string = 0) =>
  `sf://localhost/${what}?t=${get().info!.token}&p=${encodeURIComponent(path)}&v=${version}`

/** Video and audio come over a loopback socket: the player can't read `sf:` on older WebKitGTK. */
export const mediaUrl = (path: string, version: number | string = 0) =>
  `http://127.0.0.1:${get().info!.media_port}/file?t=${get().info!.token}&p=${encodeURIComponent(path)}&v=${version}`

export function KindIcon({ item, className }: { item: Pick<Item, 'name' | 'dir' | 'link' | 'broken'>; className?: string }) {
  const [Icon, color] = ICONS[kindOf(item)]
  return (
    <span className={cx('relative inline-flex shrink-0', className)}>
      <Icon className="size-full" style={{ color: item.broken ? 'var(--danger)' : color }} fill={item.dir ? 'color-mix(in oklab, var(--accent) 24%, transparent)' : 'none'} strokeWidth={1.6} />
      {item.link && <Link2 aria-label="Link" className="absolute -bottom-0.5 -right-0.5 size-[45%] rounded-sm bg-panel text-text-2" />}
    </span>
  )
}

const failed = new Set<string>()

/** A picture of the file where one can be made, its kind's icon otherwise. */
export function Thumb({ item, size }: { item: Item; size: number }) {
  const kind = kindOf(item)
  const can = !item.dir && isReal(item.path) && item.from === undefined && ['image', 'video', 'pdf'].includes(kind) && item.size > 0 && (kind !== 'pdf' || size > 32) && (kind !== 'image' || item.size < 40_000_000)
  const url = can ? sfUrl(item.name.toLowerCase().endsWith('.svg') && item.size < 500_000 ? 'file' : 'thumb', item.path, item.mtime) : ''
  const [, redraw] = useState(0)
  if (!can || failed.has(url)) return <span style={{ width: size, height: size }} className="inline-flex"><KindIcon item={item} className="size-full" /></span>
  return (
    <img
      src={url}
      alt=""
      loading="lazy"
      draggable={false}
      style={{ width: size, height: size }}
      // An edge around the picture itself, or a white page vanishes into the background.
      className={cx("object-contain", size > 32 && "drop-shadow-[0_0_1px_rgb(0_0_0/0.5)]")}
      onError={() => {
        failed.add(url)
        redraw((n) => n + 1)
      }}
    />
  )
}
