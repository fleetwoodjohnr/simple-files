import { describe, expect, it } from 'vitest'
import { eventToShortcut, formatShortcut } from '../app/commands'
import {
  ARCHIVE, compareFolders, crumbs, driveOf, globs, grouped, join, kindOf, parent, renamePlan, show, size, sortItems, type Item,
} from './files'

const item = (name: string, extra: Partial<Item> = {}): Item => ({ key: `/d/${name}`, name, path: `/d/${name}`, dir: false, link: false, broken: false, size: 0, mtime: 0, ...extra })

describe('name patterns of file dialogs', () => {
  it('matches the forms toolkits send', () => {
    const fits = globs(['*.txt', '*.tar.gz', '*.[jJ][pP][gG]', 'photo-?.png', '[!a-c]x*', 'README'])
    const yes = ['a.txt', 'A.TXT', 'b.tar.gz', 'c.jpg', 'c.JPG', 'photo-1.png', 'dx9', 'readme']
    const no = ['a.txt.bak', 'atxt', 'b.gz', 'photo-12.png', 'photo-.png', 'bx9', 'README.md', '']
    expect(yes.filter((n) => !fits(n))).toEqual([])
    expect(no.filter(fits)).toEqual([])
    expect(globs(['*'])('anything')).toBe(true)
    expect(globs([])('anything')).toBe(false)
  })
  it('takes no longer for a hostile pattern', () => {
    const start = performance.now()
    expect(globs([`${'*a'.repeat(120)}*b`])('a'.repeat(255))).toBe(false)
    expect(performance.now() - start).toBeLessThan(200)
  })
})

describe('paths', () => {
  it('walks up through folders and out of archives', () => {
    expect(parent('/a/b')).toBe('/a')
    expect(parent('/a')).toBe('/')
    expect(parent(`/a/x.zip${ARCHIVE}in/deep`)).toBe(`/a/x.zip${ARCHIVE}in`)
    expect(parent(`/a/x.zip${ARCHIVE}in`)).toBe(`/a/x.zip${ARCHIVE}`)
    expect(parent(`/a/x.zip${ARCHIVE}`)).toBe('/a')
    expect(join(`/a/x.zip${ARCHIVE}`, 'f')).toBe(`/a/x.zip${ARCHIVE}f`)
    expect(join('/', 'f')).toBe('/f')
  })
  it('names crumbs from home', () => {
    expect(crumbs('/home/u/a/b', '/home/u').map((c) => c.label)).toEqual(['Home', 'a', 'b'])
    expect(crumbs('/etc', '/home/u').map((c) => c.path)).toEqual(['/', '/etc'])
    const server = [{ name: 'nas', path: '/run/user/1/gvfs/dav:host=nas' }]
    expect(crumbs('/run/user/1/gvfs/dav:host=nas/a', '/home/u', server).map((c) => c.label)).toEqual(['nas', 'a'])
    expect(crumbs(`/x.zip${ARCHIVE}d`, '/home/u').map((c) => c.label)).toEqual(['/', 'x.zip', 'd'])
  })
  it('shows bytes that are not text as a replacement character', () => {
    expect(show('a\0ffb')).toBe('a\ufffdb')
  })
})

describe('listing', () => {
  it('sorts folders first and numbers by value', () => {
    const items = [item('f10'), item('f9'), item('z', { dir: true }), item('A')]
    expect(sortItems(items, { key: 'name', desc: false }).map((i) => i.name)).toEqual(['z', 'A', 'f9', 'f10'])
    expect(sortItems(items, { key: 'name', desc: true }).map((i) => i.name)).toEqual(['z', 'f10', 'f9', 'A'])
  })
  it('groups in first-seen order', () => {
    const groups = grouped([item('a.png'), item('b.txt'), item('c.png')], 'type')
    expect(groups.map((g) => [g.label, g.items.length])).toEqual([['Image', 2], ['Text', 1]])
  })
  it('knows kinds and sizes', () => {
    expect(kindOf(item('a.TAR.GZ'))).toBe('archive')
    expect(kindOf(item('.gitignore'))).toBe('file')
    expect([size(999), size(1500), size(999_600)]).toEqual(['999 B', '1.5 kB', '1.0 MB'])
  })
  it('compares two folders', () => {
    const there = [item('same', { mtime: 1000 }), item('changed', { size: 2 })]
    const here = [item('same', { mtime: 2500 }), item('changed', { size: 1 }), item('mine')]
    expect([...compareFolders(here, there)]).toEqual([['/d/changed', 'differs'], ['/d/mine', 'only']])
  })
  it('finds the drive a path is on', () => {
    expect(driveOf('/run/media/u/USB/a', ['/', '/run/media/u/USB'])).toBe('/run/media/u/USB')
    expect(driveOf('/run/media/u/USBx', ['/', '/run/media/u/USB'])).toBe('/')
  })
})

describe('batch rename', () => {
  const rule = { template: '{name}', find: '', replace: '', start: 1, digits: 1, regex: false }
  it('numbers and keeps extensions', () => {
    expect(renamePlan([item('a.jpg'), item('b.jpg')], { ...rule, template: 'Trip {n}', digits: 3, start: 7 })).toEqual(['Trip 007.jpg', 'Trip 008.jpg'])
  })
  it('replaces text or patterns', () => {
    expect(renamePlan([item('IMG_1.png')], { ...rule, find: 'IMG_', replace: 'photo-' })).toEqual(['photo-1.png'])
    expect(renamePlan([item('a  b')], { ...rule, find: '\\s+', replace: '_', regex: true })).toEqual(['a_b'])
    expect(renamePlan([item('a')], { ...rule, find: '(', regex: true })).toEqual(['a'])
  })
  it('never makes an empty name', () => {
    expect(renamePlan([item('abc.txt')], { ...rule, find: 'abc' })).toEqual(['abc.txt'])
  })
})

describe('shortcuts', () => {
  const key = (e: Partial<KeyboardEvent>) => eventToShortcut({ key: '', code: '', ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...e })
  it('reads keys the way they are written', () => {
    expect(key({ key: 'N', code: 'KeyN', ctrlKey: true, shiftKey: true })).toBe('Mod-Shift-n')
    expect(key({ key: 'ArrowLeft', altKey: true })).toBe('Alt-ArrowLeft')
    expect(formatShortcut('Alt-ArrowLeft')).toBe('Alt+Left')
  })
})
