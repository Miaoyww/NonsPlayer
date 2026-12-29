import { lstat, readdir, readFile, writeFile } from 'node:fs/promises'
import { join } from 'node:path'
import { zipSync } from 'fflate'

async function collect(root, current, entries) {
  for (const name of (await readdir(current)).sort()) {
    const path = join(current, name)
    const meta = await lstat(path)
    if (meta.isSymbolicLink()) throw new Error(`打包目录不允许符号链接：${name}`)
    const relative = path.slice(root.length + 1).replaceAll('\\', '/')
    if (meta.isDirectory()) await collect(root, path, entries)
    else if (meta.isFile()) entries[relative] = new Uint8Array(await readFile(path))
  }
}

export async function zipDirectory(root, destination) {
  const entries = {}
  await collect(root, root, entries)
  await writeFile(destination, zipSync(entries, { level: 6 }))
}
