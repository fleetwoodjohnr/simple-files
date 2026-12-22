import { useEffect, useRef, useState } from 'react'
import * as pdfjs from 'pdfjs-dist'
import worker from 'pdfjs-dist/build/pdf.worker.min.mjs?url'

pdfjs.GlobalWorkerOptions.workerSrc = worker

/** Draws the pages one under the other, up to `pages`. */
export default function Pdf({ url, pages }: { url: string; pages: number }) {
  const box = useRef<HTMLDivElement>(null)
  const [error, setError] = useState('')
  useEffect(() => {
    let stopped = false
    const task = pdfjs.getDocument({ url })
    const draw = async () => {
      const doc = await task.promise
      const host = box.current!
      host.replaceChildren()
      for (let n = 1; n <= Math.min(doc.numPages, pages) && !stopped; n++) {
        const page = await doc.getPage(n)
        const width = Math.max(200, host.clientWidth - 24)
        const viewport = page.getViewport({ scale: (width / page.getViewport({ scale: 1 }).width) * devicePixelRatio })
        const canvas = document.createElement('canvas')
        canvas.width = viewport.width
        canvas.height = viewport.height
        canvas.style.width = `${width}px`
        canvas.className = 'mx-auto mb-3 bg-white shadow'
        host.append(canvas)
        await page.render({ canvas, viewport }).promise
      }
    }
    draw().catch((e) => !stopped && setError(String(e.message ?? e)))
    return () => {
      stopped = true
      void task.destroy()
    }
  }, [url, pages])
  return (
    <div className="h-full overflow-auto p-3">
      {error && <p className="text-center text-text-3">This PDF could not be shown. {error}</p>}
      <div ref={box} />
    </div>
  )
}
