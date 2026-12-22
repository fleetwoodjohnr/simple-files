// The right-click menu of a pane: for the selection, or for the folder when nothing is under the pointer.
import {
  AppWindow, ArchiveRestore, ClipboardPaste, Copy, ExternalLink, FilePlus, FolderInput, FolderOpen, FolderPlus, Info, Link2,
  PackageOpen, PanelRight, Pencil, Pin, RotateCcw, Scissors, SquarePlus, Trash2, X,
} from 'lucide-react'
import { api } from '../../lib/ipc'
import { TRASH, inArchive, isArchive, isReal, parent } from '../../lib/files'
import { CtxItem, CtxSep } from '../../ui'
import { emptyTrash, extractHere, paste, pin, restore, selection, toOtherPane } from '../actions'
import { available, command, runCommand } from '../commands'
import { attempt, currentTab, navigate, type Pane } from '../store'

function Cmd({ id, icon, label }: { id: string; icon?: React.ReactNode; label?: string }) {
  const c = command(id)
  if (!c || !available(c)) return null
  return (
    <CtxItem icon={icon} shortcut={c.keys} onSelect={() => void runCommand(id)}>
      {label ?? c.label}
    </CtxItem>
  )
}

export function PaneMenu({ pane }: { pane: Pane }) {
  const items = selection(pane)
  const one = items.length === 1 ? items[0] : null
  if (pane.path === TRASH) {
    return items.length ? (
      <>
        <CtxItem icon={<RotateCcw />} onSelect={() => void restore(items)}>Restore</CtxItem>
        <Cmd id="delete" icon={<X />} />
      </>
    ) : (
      <CtxItem icon={<Trash2 />} onSelect={emptyTrash}>Empty trash</CtxItem>
    )
  }
  if (!items.length) {
    return (
      <>
        <Cmd id="new-folder" icon={<FolderPlus />} />
        <Cmd id="new-file" icon={<FilePlus />} />
        {isReal(pane.path) && !pane.search && <CtxItem icon={<ClipboardPaste />} shortcut="Mod-v" onSelect={() => void paste()}>Paste</CtxItem>}
        <CtxSep />
        <Cmd id="select-all" />
        <Cmd id="refresh" />
        {isReal(pane.path) && <CtxItem icon={<Pin />} onSelect={() => pin(pane.path)}>Pin to sidebar</CtxItem>}
        <Cmd id="properties" icon={<Info />} />
      </>
    )
  }
  const archived = inArchive(items[0].path)
  return (
    <>
      <Cmd id="open" icon={<FolderOpen />} />
      {one?.dir && <Cmd id="open-new-tab" icon={<SquarePlus />} />}
      {one?.dir && isReal(one.path) && (
        <CtxItem icon={<AppWindow />} onSelect={() => void attempt(() => api.newWindow([one.path]))}>Open in new window</CtxItem>
      )}
      <Cmd id="open-with" icon={<ExternalLink />} />
      {pane.search && one && (
        <CtxItem icon={<FolderInput />} onSelect={() => navigate(pane.id, parent(one.path), { select: one.path })}>Show in its folder</CtxItem>
      )}
      <CtxSep />
      <Cmd id="cut" icon={<Scissors />} />
      <Cmd id="copy" icon={<Copy />} />
      {one?.dir && isReal(one.path) && <CtxItem icon={<ClipboardPaste />} onSelect={() => void paste(one.path)}>Paste into folder</CtxItem>}
      <Cmd id="copy-path" />
      {currentTab().panes.length > 1 && (
        <>
          <CtxItem icon={<PanelRight />} shortcut="Alt-c" onSelect={() => toOtherPane('copy')}>Copy to other pane</CtxItem>
          {!archived && <CtxItem icon={<PanelRight />} shortcut="Alt-m" onSelect={() => toOtherPane('move')}>Move to other pane</CtxItem>}
        </>
      )}
      <CtxSep />
      {!archived && <Cmd id="rename" icon={<Pencil />} />}
      {!archived && <Cmd id="trash" icon={<Trash2 />} />}
      {one && !one.dir && isArchive(one.name) && !archived && <CtxItem icon={<ArchiveRestore />} onSelect={() => void extractHere(one)}>Extract here</CtxItem>}
      {!archived && <Cmd id="compress" icon={<PackageOpen />} />}
      {!archived && !pane.search && <Cmd id="folder-from-selection" icon={<FolderInput />} />}
      {!archived && !pane.search && <Cmd id="link" icon={<Link2 />} />}
      {one?.dir && isReal(one.path) && <CtxItem icon={<Pin />} onSelect={() => pin(one.path)}>Pin to sidebar</CtxItem>}
      <CtxSep />
      <Cmd id="properties" icon={<Info />} />
    </>
  )
}
