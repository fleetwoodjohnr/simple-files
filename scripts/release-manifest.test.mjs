// node --test scripts/release-manifest.test.mjs   (needs `npm ci`: signs with the Tauri CLI)
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { test } from 'node:test'
import { manifest, platforms } from './release-manifest.mjs'

test('file names map to updater platforms', () => {
  assert.deepEqual(platforms('Simple-Files_1.2.0_linux-x86_64.AppImage', '1.2.0'), ['linux-x86_64-appimage', 'linux-x86_64'])
  assert.deepEqual(platforms('Simple-Files_1.2.0_linux-aarch64.rpm', '1.2.0'), ['linux-aarch64-rpm'])
  assert.deepEqual(platforms('Simple-Files_1.1.0_linux-x86_64.deb', '1.2.0'), [])
  assert.deepEqual(platforms('Simple-Files_x86_64.flatpak', '1.2.0'), [])
})

test('a signed release is described; a tampered or wrongly versioned one is refused', async () => {
  const dir = await mkdtemp(path.join(tmpdir(), 'manifest-'))
  const keys = await mkdtemp(path.join(tmpdir(), 'manifest-key-'))
  try {
    const tauri = (...args) => execFileSync('npx', ['tauri', 'signer', ...args], { stdio: 'pipe' })
    tauri('generate', '--ci', '-p', '', '-w', path.join(keys, 'k'))
    const pub = (await readFile(path.join(keys, 'k.pub'), 'utf8')).trim()
    const file = path.join(dir, 'Simple-Files_1.2.0_linux-x86_64.AppImage')
    await writeFile(file, 'app')
    tauri('sign', '-f', path.join(keys, 'k'), '-p', '', '--app-version', '1.2.0', file)

    await manifest(dir, 'v1.2.0', pub, 1000, ['linux-x86_64'])
    const feed = JSON.parse(await readFile(path.join(dir, 'latest.json'), 'utf8'))
    assert.equal(feed.platforms['linux-x86_64'].url, 'https://github.com/fleetwoodjohnr/simple-files/releases/download/v1.2.0/Simple-Files_1.2.0_linux-x86_64.AppImage')
    const meta = JSON.parse(await readFile(path.join(dir, 'release-meta.json'), 'utf8'))
    assert.equal(meta.expires - meta.issued, 180 * 86400)
    assert.ok(meta.artifacts['Simple-Files_1.2.0_linux-x86_64.AppImage'])

    await assert.rejects(manifest(dir, 'v1.2.0', pub, 1000), /Incomplete release/)
    await writeFile(file, 'evil')
    await assert.rejects(manifest(dir, 'v1.2.0', pub, 1000, []), /verification failed/)
  } finally {
    await rm(dir, { recursive: true, force: true })
    await rm(keys, { recursive: true, force: true })
  }
})
