import { lstat, readdir, readFile, stat } from 'node:fs/promises'
import { join } from 'node:path'
import Ajv2020 from 'ajv/dist/2020.js'
import semver from 'semver'
import { checkedFile, validId } from './util.mjs'

export const MAX_PACKAGE_BYTES = 64 * 1024 * 1024
export const MAX_PACKAGE_FILES = 1024
export const MAX_MANIFEST_BYTES = 64 * 1024

export const ENTRY_CANDIDATES = [
  'adapter.component.wasm',
  'dist/adapter.component.wasm',
  'adapter.js',
  'dist/adapter.js'
]

const schema = JSON.parse(
  await readFile(new URL('../schemas/manifest.schema.json', import.meta.url), 'utf8')
)
const ajv = new Ajv2020({ allErrors: true, strict: false, validateFormats: false })
const validateSchema = ajv.compile(schema)

export function formatErrors(errors) {
  return errors.map((error) => `- ${error}`).join('\n')
}

function validPublicUrl(input) {
  if (
    typeof input !== 'string' ||
    [...input].length > 2048 ||
    /\s/.test(input) ||
    /[\u0000-\u001f\u007f]/.test(input)
  ) {
    return false
  }
  try {
    const url = new URL(input)
    return (
      /^https?:\/\/\S+$/.test(input) &&
      (url.protocol === 'http:' || url.protocol === 'https:') &&
      url.hostname.length > 0
    )
  } catch {
    return false
  }
}

export function validateStructure(manifest) {
  if (!validateSchema(manifest)) {
    return (validateSchema.errors ?? []).map(
      (error) => `${error.instancePath || '/'} ${error.message}`
    )
  }
  return validateSemantics(manifest)
}

function validateSettings(settings, errors) {
  if (!settings) return
  if (settings.version !== 1) errors.push('settings.version 必须为 1')
  const keys = new Set()
  const defaults = []
  for (const field of settings.fields ?? []) {
    if (keys.has(field.key)) errors.push(`settings.fields 包含重复 key：${field.key}`)
    keys.add(field.key)
    if (Buffer.byteLength(field.title) > 128)
      errors.push(`settings.${field.key}.title 超过 128 字节`)
    if (field.description != null && Buffer.byteLength(field.description) > 1024)
      errors.push(`settings.${field.key}.description 超过 1024 字节`)
    const kind = field.editor?.kind
    const def = field.default
    defaults.push(def)
    if (['text', 'textarea', 'color'].includes(kind) && typeof def !== 'string')
      errors.push(`settings.${field.key} 默认值必须为字符串`)
    if (['number', 'slider'].includes(kind) && typeof def !== 'number')
      errors.push(`settings.${field.key} 默认值必须为数字`)
    if (kind === 'switch' && typeof def !== 'boolean')
      errors.push(`settings.${field.key} 默认值必须为布尔值`)
    if (kind === 'multiselect' && !Array.isArray(def))
      errors.push(`settings.${field.key} 默认值必须为数组`)
    if (kind === 'slider') {
      const { min, max } = field.editor
      if (!Number.isFinite(min) || !Number.isFinite(max) || min >= max)
        errors.push(`settings.${field.key} slider 需要有效且 min < max 的范围`)
    }
    if (kind === 'select' || kind === 'multiselect') {
      const opts = field.editor?.options ?? []
      if (!opts.length || opts.length > 128)
        errors.push(`settings.${field.key} 需要 1 至 128 个选项`)
      if (
        kind === 'select' &&
        !opts.some((opt) => JSON.stringify(opt.value) === JSON.stringify(def))
      )
        errors.push(`settings.${field.key} 默认值必须在 options 中`)
    }
  }
  if (Buffer.byteLength(JSON.stringify(defaults)) > 64 * 1024)
    errors.push('settings 默认值总大小超过 64KiB')
}

function validateSemantics(manifest) {
  const errors = []
  if (manifest.version != null && !semver.valid(manifest.version, { loose: false })) {
    errors.push('version 必须是合法 SemVer，例如 1.0.0')
  }
  if (manifest.repository != null && !validPublicUrl(manifest.repository)) {
    errors.push('repository 必须是公开的 HTTP(S) 链接，最多 2048 字符')
  }
  for (const author of manifest.authors ?? []) {
    if (author?.link != null && !validPublicUrl(author.link)) {
      errors.push('authors[].link 必须是公开的 HTTP(S) 链接，最多 2048 字符')
    }
  }

  const hasDescriptor = Boolean(manifest.descriptor)
  const hasProvider = Boolean(manifest.resourceProvider)
  if (hasDescriptor === hasProvider) {
    errors.push('manifest 必须且只能声明 descriptor 或 resourceProvider 之一')
    return errors
  }

  if (hasDescriptor) {
    const d = manifest.descriptor
    if (!validId(d.source) || d.source === 'local') {
      errors.push('descriptor.source 必须是有效来源 ID 且不能为 local')
    }
    if (Buffer.byteLength(d.displayName) > 256) errors.push('descriptor.displayName 超过 256 字节')
    if (d.description != null && [...d.description].length > 1024)
      errors.push('descriptor.description 超过 1024 字符')
    const loginMethods = d.loginMethods ?? []
    if (loginMethods.length > 0 && !(d.capabilities ?? []).includes('account')) {
      errors.push('声明 descriptor.loginMethods 时 capabilities 必须包含 account')
    }
    const connectionMethods = manifest.connectionMethods ?? []
    if (connectionMethods.length > 0 && !(d.capabilities ?? []).includes('account')) {
      errors.push('声明 connectionMethods 时 capabilities 必须包含 account')
    }
    for (const [kind, template] of Object.entries(d.shareLinkTemplates ?? {})) {
      const matches = String(template).match(/\{id\}/g) ?? []
      if (matches.length !== 1) {
        errors.push(`shareLinkTemplates.${kind} 必须恰好包含一个 {id}`)
        continue
      }
      try {
        const parsed = new URL(String(template).replace('{id}', 'entity-id'))
        if (
          (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') ||
          !parsed.hostname ||
          parsed.hostname.includes('entity-id')
        ) {
          errors.push(`shareLinkTemplates.${kind} 模板无效或尝试将 {id} 注入主机名`)
        }
      } catch {
        errors.push(`shareLinkTemplates.${kind} 不是有效 HTTP(S) 链接`)
      }
    }
  } else {
    const p = manifest.resourceProvider
    if (!validId(p.id) || p.id === 'local' || p.id === 'official') {
      errors.push('resourceProvider.id 必须是有效 ID 且不能为 local 或 official')
    }
    if (Buffer.byteLength(p.displayName) > 256)
      errors.push('resourceProvider.displayName 超过 256 字节')
    if (p.description != null && [...p.description].length > 1024)
      errors.push('resourceProvider.description 超过 1024 字符')
    const platforms = new Set(p.platforms ?? [])
    for (const sp of p.searchPlatforms ?? []) {
      if (!platforms.has(sp)) {
        errors.push(`resourceProvider.searchPlatforms 中的 ${sp} 必须包含在 platforms 中`)
      }
    }
    if (manifest.permissions?.credentials) {
      errors.push('独立音源适配器不能申请 permissions.credentials')
    }
  }

  validateSettings(manifest.settings, errors)
  return errors
}

async function scanDirectory(dir, state = { files: 0, bytes: 0 }) {
  for (const entry of await readdir(dir)) {
    const full = join(dir, entry)
    const meta = await lstat(full)
    if (meta.isSymbolicLink()) throw new Error(`包内不允许符号链接：${entry}`)
    state.files += 1
    state.bytes += meta.size
    if (state.files > MAX_PACKAGE_FILES || state.bytes > MAX_PACKAGE_BYTES) {
      throw new Error('适配器包超过文件数（1024）或总大小（64MiB）上限')
    }
    if (meta.isDirectory()) {
      await scanDirectory(full, state)
    }
  }
  return state
}

export async function findEntry(root) {
  for (const candidate of ENTRY_CANDIDATES) {
    try {
      const file = await checkedFile(root, candidate)
      return {
        relative: candidate,
        full: file,
        runtime: candidate.endsWith('.js') ? 'quickjs' : 'wasm'
      }
    } catch {
      // try next candidate
    }
  }
  return null
}

export async function validateAdapterManifest(manifest, { root } = {}) {
  const errors = validateStructure(manifest)
  if (errors.length || !root) return errors
  try {
    const manifestFile = await checkedFile(root, 'manifest.json')
    if ((await stat(manifestFile)).size > MAX_MANIFEST_BYTES) {
      errors.push('manifest.json 超过 64KiB')
    }
  } catch (error) {
    errors.push(error.message)
  }
  const entry = await findEntry(root)
  if (!entry) {
    errors.push(
      '适配器包缺少入口文件：需提供 adapter.component.wasm、dist/adapter.component.wasm、adapter.js 或 dist/adapter.js'
    )
  }
  try {
    await scanDirectory(root)
  } catch (error) {
    errors.push(error.message)
  }
  return errors
}
