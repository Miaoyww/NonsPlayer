import { readFile, stat } from 'node:fs/promises'
import { fileURLToPath } from 'node:url'
import Ajv2020 from 'ajv/dist/2020.js'
import semver from 'semver'
import { checkedFile, safeRelative, validId } from './util.mjs'

const packageJson = JSON.parse(await readFile(new URL('../package.json', import.meta.url), 'utf8'))
export const SDK_VERSION = packageJson.version
export const PLUGIN_API_VERSION = packageJson.nons?.pluginApi ?? packageJson.version
export const UI_API_VERSION = packageJson.nons?.uiApi ?? packageJson.version

let schema
try {
  schema = JSON.parse(
    await readFile(new URL('../schemas/manifest.schema.json', import.meta.url), 'utf8')
  )
} catch {
  throw new Error('缺少 schemas/manifest.schema.json，请先在 SDK 仓库运行 pnpm run sync:assets')
}
const ajv = new Ajv2020({ allErrors: true, strict: false, validateFormats: false })
const validateSchema = ajv.compile(schema)

const EXPORT_PATTERN = /^[a-zA-Z0-9_]{1,128}$/

export function formatErrors(errors) {
  return errors.map((error) => `- ${error}`).join('\n')
}

export function validateStructure(manifest) {
  if (!validateSchema(manifest)) {
    return (validateSchema.errors ?? []).map(
      (error) => `${error.instancePath || '/'} ${error.message}`
    )
  }
  return validateSemantics(manifest)
}

function validateSemantics(manifest) {
  const errors = []
  const c = manifest.contributes ?? {}
  if (!validId(manifest.id)) errors.push('id 必须是 1 至 64 位小写字母、数字或连字符，且以字母开头')
  if (manifest.name.trim().length === 0 || Buffer.byteLength(manifest.name) > 128)
    errors.push('name 必须是 1 至 128 字节的非空文本')
  if (
    manifest.description != null &&
    (manifest.description.trim().length === 0 ||
      [...manifest.description].length > 1024 ||
      !/\S/.test(manifest.description))
  )
    errors.push('description 必须是 1 至 1024 个字符的非空文本')
  if (manifest.repository != null && !validRepository(manifest.repository))
    errors.push('repository 必须是 HTTP(S) 链接，最多 2048 个字符')
  for (const author of manifest.authors ?? []) {
    if (author?.link != null && !validRepository(author.link))
      errors.push('authors.link 必须是 HTTP(S) 链接，最多 2048 个字符')
  }
  if (!semver.valid(manifest.version, { loose: false }))
    errors.push('version 必须是 SemVer，例如 1.0.0')
  const engines = manifest.engines ?? {}
  for (const [key, current] of [
    ['pluginApi', PLUGIN_API_VERSION],
    ['uiApi', UI_API_VERSION]
  ]) {
    const range = engines[key]
    if (typeof range !== 'string' || !semver.validRange(range))
      errors.push(`engines.${key} 必须是有效的 SemVer 范围`)
    else if (!semver.satisfies(current, range))
      errors.push(`engines.${key} 与当前 SDK ${current} 不兼容`)
  }
  if (typeof engines.app !== 'string' || !semver.validRange(engines.app))
    errors.push('engines.app 必须是有效的 SemVer 范围')
  if (manifest.fileRoots?.length) {
    if (manifest.fileRoots.length !== 1 || manifest.fileRoots[0] !== '*')
      errors.push('fileRoots 当前仅支持 ["*"]')
    if (!manifest.permissions.includes('files:selected'))
      errors.push('fileRoots 需要 files:selected 权限')
  }
  const hasIpc = manifest.permissions.includes('ipc:connect')
  if (hasIpc && !manifest.ipcChannels?.length)
    errors.push('声明 ipc:connect 权限时必须在 ipcChannels 中显式列出通道白名单')
  if (manifest.ipcChannels?.length && !hasIpc) errors.push('ipcChannels 需要 ipc:connect 权限')
  if ((manifest.ipcChannels?.length ?? 0) > 32) errors.push('ipcChannels 最多声明 32 项')
  for (const channel of manifest.ipcChannels ?? []) {
    if (
      typeof channel !== 'string' ||
      channel.length === 0 ||
      Buffer.byteLength(channel) > 256 ||
      !/^[A-Za-z0-9._\-/*]+$/.test(channel) ||
      channel.split('/').some((segment) => segment === '' || segment === '.' || segment === '..')
    )
      errors.push(`ipcChannels 包含无效通道模式：${channel}`)
  }
  const hasSpawn = manifest.permissions.includes('process:spawn')
  if (hasSpawn && !manifest.processPrograms?.length)
    errors.push('声明 process:spawn 权限时必须在 processPrograms 中显式列出程序白名单')
  if (manifest.processPrograms?.length && !hasSpawn)
    errors.push('processPrograms 需要 process:spawn 权限')
  if ((manifest.processPrograms?.length ?? 0) > 32) errors.push('processPrograms 最多声明 32 项')
  for (const program of manifest.processPrograms ?? []) {
    if (
      typeof program !== 'string' ||
      program.trim().length === 0 ||
      Buffer.byteLength(program) > 512 ||
      /[\0"\r\n]/.test(program)
    )
      errors.push(`processPrograms 包含无效程序模式：${program}`)
  }
  if (manifest.backend != null) {
    if (!safeRelative(manifest.backend)) errors.push('backend 路径无效')
    else if (!manifest.backend.endsWith('.wasm') && !manifest.backend.endsWith('.js'))
      errors.push('backend 必须以 .wasm 或 .js 结尾')
  }
  if (manifest.frontend != null) {
    if (!safeRelative(manifest.frontend)) errors.push('frontend 路径无效')
    else if (!manifest.frontend.endsWith('.mjs')) errors.push('frontend 必须以 .mjs 结尾')
  }
  if (manifest.configuration != null) {
    if (!safeRelative(manifest.configuration) || !manifest.configuration.endsWith('.json'))
      errors.push('configuration 必须是包内相对 JSON 路径')
  }
  const hasUiContributions =
    c.views?.length ||
    c.pages?.length ||
    c.navigation?.length ||
    c.contextMenus?.length ||
    c.windows?.length
  if (hasUiContributions && (manifest.frontend == null || !manifest.permissions.includes('ui')))
    errors.push('UI 扩展需要 frontend 与 ui 权限')
  if ((c.windows?.length ?? 0) > 4) errors.push('contributes.windows 最多 4 个')
  if (c.windows?.length && !manifest.permissions.includes('window:manage'))
    errors.push('contributes.windows 需要 window:manage 权限')
  if ((c.contextMenus?.length ?? 0) > 16) errors.push('contributes.contextMenus 最多 16 个')
  if (c.songMenuHides?.length && !manifest.permissions.includes('ui'))
    errors.push('contributes.songMenuHides 需要 ui 权限')

  const ids = new Set()
  for (const [kind, items] of [
    ['views', c.views ?? []],
    ['pages', c.pages ?? []],
    ['windows', c.windows ?? []],
    ['contextMenus', c.contextMenus ?? []]
  ]) {
    for (const item of items) {
      if (!validId(item.id) || ids.has(item.id))
        errors.push(`contributes.${kind} 的 id 无效或重复：${item.id}`)
      else ids.add(item.id)
      if (!EXPORT_PATTERN.test(item.export))
        errors.push(`contributes.${kind} 的 export 无效：${item.export}`)
    }
  }
  const fullscreenPanelViews =
    c.views?.filter((view) => view.slot === 'fullscreen.player.panel') ?? []
  const fullscreenActionViews =
    c.views?.filter((view) => view.slot === 'fullscreen.player.actions') ?? []
  if (
    c.views?.some(
      (view) =>
        !['main.overlay', 'fullscreen.player.panel', 'fullscreen.player.actions'].includes(
          view.slot
        )
    )
  )
    errors.push('contributes.views 包含未知 slot')
  if (fullscreenPanelViews.length > 8) errors.push('全屏播放器面板页最多 8 个')
  if (fullscreenActionViews.length > 8) errors.push('全屏播放器操作按钮最多 8 个')
  for (const view of c.views ?? []) {
    if (
      view.slot === 'fullscreen.player.panel' &&
      (typeof view.label !== 'string' ||
        view.label.trim().length === 0 ||
        Buffer.byteLength(view.label) > 128)
    )
      errors.push(`fullscreen.player.panel 需要有效的 label：${view.id}`)
    else if (view.slot !== 'fullscreen.player.panel' && view.label != null)
      errors.push(`仅 fullscreen.player.panel 支持 label：${view.id}`)
  }
  const paths = new Set()
  for (const page of c.pages ?? []) {
    if (
      !page.path.startsWith('/') ||
      /[?#\\%:]/.test(page.path) ||
      page.path.split('/').some((part) => part === '..' || part === '.') ||
      paths.has(page.path)
    )
      errors.push(`contributes.pages 路径无效或重复：${page.path}`)
    else paths.add(page.path)
  }
  for (const menu of c.contextMenus ?? []) {
    if (
      menu.target !== 'song' ||
      !validId(menu.source) ||
      menu.label.trim().length === 0 ||
      Buffer.byteLength(menu.label) > 128 ||
      (menu.icon != null && !validId(menu.icon))
    )
      errors.push(`contributes.contextMenus 无效：${menu.id}`)
  }
  for (const navigation of c.navigation ?? []) {
    if (
      (navigation.category != null && navigation.category !== 'tool') ||
      !validId(navigation.id) ||
      ids.has(navigation.id) ||
      navigation.label.trim().length === 0 ||
      Buffer.byteLength(navigation.label) > 128 ||
      !(c.pages ?? []).some((page) => page.id === navigation.page)
    )
      errors.push(`contributes.navigation 无效：${navigation.id}`)
    else ids.add(navigation.id)
  }
  return errors
}

function validRepository(repository) {
  if (
    [...repository].length > 2048 ||
    /\s/.test(repository) ||
    /[\u0000-\u001f\u007f]/.test(repository)
  )
    return false
  let url
  try {
    url = new URL(repository)
  } catch {
    return false
  }
  return (
    /^https?:\/\/\S+$/.test(repository) &&
    ['http:', 'https:'].includes(url.protocol) &&
    url.hostname.length > 0
  )
}

/** Structural checks plus packaged-file checks when root is the built plugin directory. */
export async function validateManifest(manifest, { root } = {}) {
  const errors = validateStructure(manifest)
  if (errors.length || !root) return errors
  const manifestFile = await checkedFile(root, 'manifest.json').catch((error) => {
    errors.push(error.message)
  })
  if (manifestFile && (await stat(manifestFile)).size > 64 * 1024)
    errors.push('manifest.json 超过 64KiB')
  if (errors.length) return errors
  if (manifest.backend != null) {
    try {
      await checkedFile(root, manifest.backend)
    } catch (error) {
      errors.push(error.message)
    }
  }
  if (manifest.frontend != null) {
    try {
      const file = await checkedFile(root, manifest.frontend)
      if ((await stat(file)).size > 8 * 1024 * 1024) errors.push('frontend 超过 8MiB 上限')
    } catch (error) {
      errors.push(error.message)
    }
  }
  if (manifest.configuration != null) {
    try {
      await checkedFile(root, manifest.configuration)
    } catch (error) {
      errors.push(error.message)
    }
  }
  return errors
}
