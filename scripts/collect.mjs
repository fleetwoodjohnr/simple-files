// Copies the installers into <out> under predictable names without spaces:
//   Simple-Files_<version>_<build>.<ext>
//   node scripts/collect.mjs <target release dir> <out> <build>
// Fails if one of the three is missing.
import { copyFileSync, mkdirSync, readFileSync, readdirSync } from 'node:fs'
import path from 'node:path'

const [release, out, build] = process.argv.slice(2)
const { version } = JSON.parse(readFileSync('package.json', 'utf8'))

mkdirSync(out, { recursive: true })
for (const [folder, suffix] of [['appimage', '.AppImage'], ['deb', '.deb'], ['rpm', '.rpm']]) {
  const dir = path.join(release, 'bundle', folder)
  const found = readdirSync(dir).filter((f) => f.endsWith(suffix))
  if (found.length !== 1) throw new Error(`expected one ${suffix} in ${dir}, found ${found.length}`)
  copyFileSync(path.join(dir, found[0]), path.join(out, `Simple-Files_${version}_${build}${suffix}`))
}
