// One registry for buttons, the command palette and keyboard shortcuts (Simple Suite pattern).

export interface Command {
  id: string
  label: string
  keys?: string
  /** A second shortcut. */
  alt?: string
  /** Also runs while typing in a field. */
  global?: boolean
  when?: () => boolean
  run: () => unknown
}

const commands = new Map<string, Command>()

export const define = (...list: Command[]) => list.forEach((c) => commands.set(c.id, c))
export const forget = (...ids: string[]) => ids.forEach((id) => commands.delete(id))
export const allCommands = () => [...commands.values()]
export const command = (id: string) => commands.get(id)
export const available = (c: Command) => !c.when || c.when()

export async function runCommand(id: string) {
  const c = commands.get(id)
  if (c && available(c)) await c.run()
}

export function formatShortcut(s: string | undefined): string {
  if (!s) return ''
  return s
    .split('-')
    .map((k) => (k === 'Mod' ? 'Ctrl' : k === ' ' ? 'Space' : k.startsWith('Arrow') ? k.slice(5) : k.length === 1 ? k.toUpperCase() : k))
    .join('+')
}

type Keys = Pick<KeyboardEvent, 'key' | 'code' | 'ctrlKey' | 'metaKey' | 'altKey' | 'shiftKey'>

/** `Mod-Shift-l`, `Alt-ArrowLeft`, `F5`. */
export function eventToShortcut(e: Keys): string {
  const parts: string[] = []
  const mod = e.ctrlKey || e.metaKey
  if (mod) parts.push('Mod')
  if (e.altKey) parts.push('Alt')
  let key = e.key
  if ((mod || e.altKey) && /^(Key[A-Z]|Digit\d)$/.test(e.code)) key = e.code.replace(/^(Key|Digit)/, '').toLowerCase()
  else if (key.length === 1) key = key.toLowerCase()
  if (e.shiftKey) parts.push('Shift')
  parts.push(key)
  return parts.join('-')
}

export function handleKeydown(e: KeyboardEvent) {
  if (e.isComposing || e.defaultPrevented) return
  const combo = eventToShortcut(e)
  const target = e.target as HTMLElement | null
  const inField = !!target?.closest?.('input, textarea, select, [role=dialog], [role=menu]')
  // A bare character is typing, never a shortcut.
  if (combo.length === 1 || /^Shift-.$/.test(combo)) return
  for (const c of commands.values()) {
    if (c.keys !== combo && c.alt !== combo) continue
    if ((inField && !c.global) || !available(c)) return
    e.preventDefault()
    e.stopPropagation()
    void c.run()
    return
  }
}
