// Running operations, their name conflicts, the message line and the drag ghost.
import { useState } from 'react'
import { Pause, Play, X } from 'lucide-react'
import { api, type Choice, type Side } from '../lib/ipc'
import { basename, date, parent, show, size } from '../lib/files'
import { Btn, IconBtn, Modal } from '../ui'
import { undo } from './actions'
import { set, useApp, type Job } from './store'
import { KindIcon } from './views/icons'

function remaining(job: Job): string {
  const seconds = (Date.now() - job.started) / 1000
  if (seconds < 2 || !job.done_bytes) return ''
  const rate = job.done_bytes / seconds
  const left = Math.max(0, (job.total_bytes - job.done_bytes) / rate)
  const time = left > 90 ? `${Math.round(left / 60)} min` : `${Math.ceil(left)} s`
  return `${size(rate)}/s, about ${time} left`
}

function Card({ job }: { job: Job }) {
  const share = job.total_bytes ? job.done_bytes / job.total_bytes : job.total_items ? job.done_items / job.total_items : 0
  const pause = () => {
    void api.opControl(job.id, job.paused ? 'resume' : 'pause')
    set((s) => ({ jobs: s.jobs.map((j) => (j.id === job.id ? { ...j, paused: !j.paused } : j)) }))
  }
  return (
    <li className="slide-up rounded-xl border border-border bg-elev p-3 shadow-[var(--shadow-pop)]">
      <div className="flex items-center gap-2">
        <span className="min-w-0 flex-1 truncate text-[12.5px] font-medium">{job.label}</span>
        <IconBtn label={job.paused ? 'Resume' : 'Pause'} size="sm" onClick={pause}>
          {job.paused ? <Play className="size-3.5" /> : <Pause className="size-3.5" />}
        </IconBtn>
        <IconBtn label="Cancel" size="sm" onClick={() => void api.opControl(job.id, 'cancel')}>
          <X className="size-3.5" />
        </IconBtn>
      </div>
      <div role="progressbar" aria-label={job.label} aria-valuenow={Math.round(share * 100)} className="my-1.5 h-1.5 overflow-hidden rounded-full bg-hover">
        <div className="h-full rounded-full bg-accent transition-[width]" style={{ width: `${Math.min(100, share * 100)}%` }} />
      </div>
      <p className="truncate text-[11.5px] text-text-3">
        {job.paused ? 'Paused' : job.total_bytes ? `${size(job.done_bytes)} of ${size(job.total_bytes)} ${remaining(job)}` : job.current ? show(job.current) : 'Waiting…'}
      </p>
    </li>
  )
}

function Which({ title, side }: { title: string; side: Side }) {
  return (
    <div className="flex items-center gap-3 rounded-lg border border-border p-2.5">
      <KindIcon item={{ name: basename(side.path), dir: side.dir, link: false, broken: false }} className="size-8" />
      <div className="min-w-0">
        <p className="text-[12px] font-medium text-text-2">{title}</p>
        <p className="truncate text-[12px] text-text-3">{show(parent(side.path))}</p>
        <p className="text-[12px]">{side.dir ? 'Folder' : size(side.size)} · {date(side.mtime)}</p>
      </div>
    </div>
  )
}

function Conflict({ job }: { job: Job }) {
  const [all, setAll] = useState(false)
  const c = job.conflict!
  const answer = (choice: Choice | null) => {
    set((s) => ({ jobs: s.jobs.map((j) => (j.id === job.id ? { ...j, conflict: null } : j)) }))
    void api.opAnswer(job.id, choice, all)
  }
  return (
    <Modal
      open
      onOpenChange={() => answer(null)}
      width={520}
      title={`“${show(basename(c.to.path))}” already exists`}
      description={c.mismatch ? 'One is a file and the other a folder, so neither can replace the other.' : c.merge ? 'Merging puts the contents together and asks about files with the same name.' : 'Replacing cannot be undone.'}
      footer={
        <>
          <label className="mr-auto flex items-center gap-2 text-[12.5px]">
            <input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} /> Do this for all
          </label>
          <Btn variant="ghost" onClick={() => answer(null)}>Cancel</Btn>
          <Btn onClick={() => answer('skip')}>Skip</Btn>
          {!c.mismatch && <Btn onClick={() => answer('replace')}>{c.merge ? 'Merge' : 'Replace'}</Btn>}
          <Btn autoFocus variant="primary" onClick={() => answer('keep-both')}>Keep both</Btn>
        </>
      }
    >
      <div className="space-y-2">
        <Which title="Coming in" side={c.from} />
        <Which title="Already there" side={c.to} />
      </div>
    </Modal>
  )
}

export function Jobs() {
  const jobs = useApp((s) => s.jobs)
  const toast = useApp((s) => s.toast)
  const drag = useApp((s) => s.drag)
  const asking = jobs.find((j) => j.conflict)
  return (
    <>
      {/* Small quick operations finish before their card would be seen. */}
      <ul aria-label="File operations" className="pointer-events-auto fixed bottom-9 right-3 z-[60] w-80 space-y-2">
        {jobs.map((job) => <Card key={job.id} job={job} />)}
      </ul>
      {asking && <Conflict key={`${asking.id} ${asking.conflict!.to.path}`} job={asking} />}
      <div role="status" className="pointer-events-none fixed bottom-9 left-1/2 z-[95] -translate-x-1/2">
        {toast && (
          <div key={toast.id} className="slide-up pointer-events-auto flex items-center gap-3 rounded-lg bg-[#1c1c22] px-3 py-2 text-[12.5px] text-white shadow-lg dark:bg-[#f0f0f3] dark:text-[#18181b]">
            {toast.text}
            {toast.undo && (
              <button className="font-semibold underline" onClick={() => { set({ toast: null }); void undo() }}>Undo</button>
            )}
          </div>
        )}
      </div>
      {drag && (
        <div className="pointer-events-none fixed z-[100] rounded-md bg-accent px-2 py-1 text-[12px] font-medium text-accent-fg shadow-lg" style={{ left: drag.x + 14, top: drag.y + 10 }}>
          {drag.copy ? 'Copy ' : ''}{drag.paths.length === 1 ? show(basename(drag.paths[0])) : `${drag.paths.length} items`}
        </div>
      )}
    </>
  )
}
