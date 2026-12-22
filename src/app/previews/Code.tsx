import { useMemo } from 'react'
import hljs from 'highlight.js/lib/common'
import './code.css'

const ALIASES: Record<string, string> = { rs: 'rust', py: 'python', sh: 'bash', zsh: 'bash', js: 'javascript', ts: 'typescript', tsx: 'typescript', jsx: 'javascript', yml: 'yaml', h: 'c', hpp: 'cpp', rb: 'ruby', kt: 'kotlin', htm: 'xml', html: 'xml', svg: 'xml', toml: 'ini', conf: 'ini' }

export default function Code({ text, language }: { text: string; language: string }) {
  const name = ALIASES[language] ?? language
  // highlight.js escapes the text; its output is only <span class="hljs-…"> around it.
  const html = useMemo(() => (name && text.length < 100_000 && hljs.getLanguage(name) ? hljs.highlight(text, { language: name, ignoreIllegals: true }).value : null), [text, name])
  const style = 'whitespace-pre-wrap break-words font-mono text-[12px] leading-relaxed'
  return html === null ? <pre className={style}>{text}</pre> : <pre className={style} dangerouslySetInnerHTML={{ __html: html }} />
}
