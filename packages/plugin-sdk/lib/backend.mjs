import { access, copyFile, mkdir, readFile, writeFile } from 'node:fs/promises'
import { basename, dirname, join, resolve } from 'node:path'
import { build } from 'vite'

async function exists(path) {
  return access(path).then(
    () => true,
    () => false
  )
}

async function detectJsBackendEntry(project) {
  for (const candidate of [
    'backend/index.ts',
    'backend/index.mts',
    'backend/index.mjs',
    'backend/index.js'
  ]) {
    if (await exists(join(project, candidate))) return candidate
  }
  return null
}

/**
 * Builds or copies a QuickJS plugin backend (`manifest.backend` ending in `.js`).
 * If `backend/index.{ts,js}` exists, bundles it to a single-file QuickJS-NG IIFE script;
 * otherwise copies the prebuilt `<manifest.backend>` file from the project root.
 */
export async function buildJsBackend(project, out, relativeTarget) {
  const destination = resolve(out, relativeTarget)
  const outDir = dirname(destination)
  const outFileName = basename(destination)
  await mkdir(outDir, { recursive: true })

  const sourceEntry = await detectJsBackendEntry(project)
  if (!sourceEntry) {
    const prebuilt = resolve(project, relativeTarget)
    if (!(await exists(prebuilt))) {
      throw new Error(
        `未找到 QuickJS 后端源码入口（backend/index.ts|js）或预构建文件（${relativeTarget}）`
      )
    }
    await copyFile(prebuilt, destination)
    return destination
  }

  const globalName = '__nonsPluginBackendExport'
  await build({
    configFile: false,
    root: project,
    logLevel: 'warn',
    build: {
      outDir,
      emptyOutDir: false,
      target: 'es2022',
      minify: false,
      lib: {
        entry: resolve(project, sourceEntry),
        name: globalName,
        formats: ['iife'],
        fileName: () => outFileName
      },
      rolldownOptions: {
        output: {
          exports: 'named'
        }
      }
    }
  })

  const raw = await readFile(destination, 'utf8')
  const wrapped = `${raw}\n;(function () {\n  var __exp = typeof ${globalName} !== 'undefined' ? ${globalName} : null;\n  var __api = __exp && typeof __exp.call === 'function' ? __exp : (__exp && __exp.default && typeof __exp.default.call === 'function' ? __exp.default : __exp);\n  if (typeof module === 'object' && module) module.exports = __api;\n  else globalThis.module = { exports: __api };\n})();\n`
  await writeFile(destination, wrapped, 'utf8')
  return destination
}
