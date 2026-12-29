import { readFile, writeFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { build } from 'vite'

/**
 * Bundles a TS/ESM/CJS adapter entry into a single-file QuickJS-NG compatible script
 * that assigns its resolved export object (`default` or namespace) to `module.exports`.
 */
export async function bundleQuickJsEntry(project, entry, outDir, outFileName = 'adapter.js') {
  const globalName = '__nonsBundleExport'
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
        entry: resolve(project, entry),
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
  const outputPath = resolve(outDir, outFileName)
  const raw = await readFile(outputPath, 'utf8')
  const wrapped = `${raw}\n;(function () {\n  var __exp = typeof ${globalName} !== 'undefined' ? ${globalName} : null;\n  var __api = __exp && typeof __exp.call === 'function' ? __exp : (__exp && __exp.default && typeof __exp.default.call === 'function' ? __exp.default : __exp);\n  if (typeof module === 'object' && module) module.exports = __api;\n  else globalThis.module = { exports: __api };\n})();\n`
  await writeFile(outputPath, wrapped, 'utf8')
  return outputPath
}
