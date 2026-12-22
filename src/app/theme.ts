import { ACCENTS } from './accents'
import { set } from './store'

/** Kept in localStorage so it applies before the first paint (public/theme-boot.js). */
export type ThemePref = 'light' | 'dark' | 'system'
const KEY = 'simple-files-theme'
const ACCENT_KEY = 'simple-files-accent'
const DARK = '(prefers-color-scheme: dark)'

export function storedTheme(): ThemePref {
  const v = localStorage.getItem(KEY)
  return v === 'light' || v === 'dark' ? v : 'system'
}

export function applyTheme(pref: ThemePref) {
  localStorage.setItem(KEY, pref)
  document.documentElement.classList.toggle('dark', pref === 'dark' || (pref === 'system' && matchMedia(DARK).matches))
  set({ theme: pref })
}

export function applyAccent(id: string) {
  const a = ACCENTS.find((x) => x.id === id) ?? ACCENTS[0]
  localStorage.setItem(ACCENT_KEY, a.id)
  document.documentElement.style.setProperty('--accent', a.color)
  set({ accent: a.id })
}

export function startTheme() {
  applyAccent(localStorage.getItem(ACCENT_KEY) ?? '')
  applyTheme(storedTheme())
  matchMedia(DARK).addEventListener('change', () => storedTheme() === 'system' && applyTheme('system'))
}
