import { spawnSync } from 'node:child_process'
import { access, copyFile, mkdir, readFile, rm } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { dirname, join, resolve, sep } from 'node:path'
import { bundleQuickJsEntry } from './bundle.mjs'
import { findEntry, formatErrors, validateAdapterManifest } from './manifest.mjs'
import { zipDirectory } from './zip.mjs'

const require = createRequire(import.meta.url)

async function exists(path) {
  return access(path).then(
    () => true,
    () => false
  )
}

function runTypecheck(project) {
  const tsc = require.resolve('typescript/bin/tsc')
  const result = spawnSync(
    process.execPath,
    [tsc, '--noEmit', '-p', join(project, 'tsconfig.json')],
    {
      cwd: project,
      encoding: 'utf8'
    }
  )
  return {
    ok: result.status === 0,
    text: `${result.stdout ?? ''}${result.stderr ?? ''}`.trim()
  }
}

async function detectSourceEntry(project, explicit) {
  if (explicit) {
    const full = resolve(project, explicit)
    if (!(await exists(full))) throw new Error(`指定的入口文件不存在：${explicit}`)
    return explicit
  }
  for (const candidate of ['src/index.ts', 'src/index.mts', 'src/index.mjs', 'src/index.js']) {
    if (await exists(join(project, candidate))) return candidate
  }
  return null
}

export async function buildAdapter(options = {}) {
  const project = resolve(options.project ?? process.cwd())
  const manifestPath = join(project, 'manifest.json')
  const manifest = JSON.parse(await readFile(manifestPath, 'utf8'))
  const structural = await validateAdapterManifest(manifest)
  if (structural.length) {
    throw new Error(`manifest.json 未通过校验：\n${formatErrors(structural)}`)
  }

  const id = manifest.descriptor?.source ?? manifest.resourceProvider?.id
  const version = manifest.version ?? '0.0.0'
  const out = resolve(options.out ?? join(project, 'dist'))
  if (out === project || project.startsWith(out + sep)) {
    throw new Error('构建输出目录不能是适配器根目录或其上级目录')
  }

  const prebuilt = await findEntry(project)
  const sourceEntry = await detectSourceEntry(project, options.entry)
  const preservePrebuiltInOut =
    !sourceEntry && prebuilt && resolve(prebuilt.full).startsWith(out + sep)

  if (!preservePrebuiltInOut) {
    await rm(out, { recursive: true, force: true })
    await mkdir(out, { recursive: true })
  }

  if (sourceEntry) {
    if (options.typecheck !== false && (await exists(join(project, 'tsconfig.json')))) {
      const check = runTypecheck(project)
      if (!check.ok) throw new Error(`TypeScript 检查失败：\n${check.text}`)
    }
    await bundleQuickJsEntry(project, sourceEntry, out, 'adapter.js')
  } else if (prebuilt) {
    const destName = prebuilt.runtime === 'quickjs' ? 'adapter.js' : 'adapter.component.wasm'
    const destination = join(out, destName)
    if (resolve(prebuilt.full) !== resolve(destination)) {
      await mkdir(dirname(destination), { recursive: true })
      await copyFile(prebuilt.full, destination)
    }
  } else {
    throw new Error(
      '未找到 QuickJS 源码入口（src/index.ts|js）或预构建产物（adapter.js / adapter.component.wasm）'
    )
  }

  await copyFile(manifestPath, join(out, 'manifest.json'))
  for (const licenseName of ['License', 'LICENSE', 'LICENSE.md']) {
    if (await exists(join(project, licenseName))) {
      await copyFile(join(project, licenseName), join(out, licenseName))
      break
    }
  }

  const packaged = await validateAdapterManifest(manifest, { root: out })
  if (packaged.length) {
    throw new Error(`构建产物未通过校验：\n${formatErrors(packaged)}`)
  }

  const zip =
    options.zip === false ? null : resolve(options.zipPath ?? join(project, `${id}-${version}.zip`))
  if (zip) await zipDirectory(out, zip)
  return { out, zip, id, version }
}
