import { lstat } from 'node:fs/promises'
import { join, resolve, sep } from 'node:path'

const ID_PATTERN = /^[a-z][a-z0-9-]{0,63}$/
const RESERVED_WINDOWS = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\..*)?$/i

export function validId(value) {
  return typeof value === 'string' && ID_PATTERN.test(value)
}

export function safeRelative(path) {
  if (typeof path !== 'string' || !path || path.length > 512) return false
  if (/[\\:\0%?#]/.test(path) || path.startsWith('/')) return false
  const parts = path.split('/')
  return parts.every(
    (part) =>
      part &&
      part !== '.' &&
      part !== '..' &&
      !part.endsWith('.') &&
      !part.endsWith(' ') &&
      !RESERVED_WINDOWS.test(part)
  )
}

export async function checkedFile(root, relative) {
  if (!safeRelative(relative)) throw new Error(`路径无效：${relative}`)
  const base = resolve(root)
  let current = base
  for (const part of relative.split('/')) {
    current = join(current, part)
    const meta = await lstat(current).catch(() => {
      throw new Error(`缺少文件：${relative}`)
    })
    if (meta.isSymbolicLink()) throw new Error(`包内不允许符号链接：${relative}`)
  }
  const meta = await lstat(current)
  if (!meta.isFile()) throw new Error(`不是常规文件：${relative}`)
  if (!current.startsWith(base + sep)) throw new Error(`路径越界：${relative}`)
  return current
}
