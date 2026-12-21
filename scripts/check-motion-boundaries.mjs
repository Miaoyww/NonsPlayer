#!/usr/bin/env node
/**
 * Guardrail check for mobile motion architecture boundaries.
 * Reports any S-Tier violations (clipPath / blur animation) and legacy back listeners.
 */
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, relative } from 'node:path'

const ROOT = join(process.cwd(), 'app', 'src')
const CHECK_DIRS = [join(ROOT, 'features'), join(ROOT, 'motion'), join(ROOT, 'components')]

function walk(dir, files = []) {
  for (const entry of readdirSync(dir)) {
    const full = join(dir, entry)
    const stat = statSync(full)
    if (stat.isDirectory()) walk(full, files)
    else if (/\.(ts|tsx|css)$/.test(entry)) files.push(full)
  }
  return files
}

const forbidden = [
  { id: 'clip-path-anim', regex: /clipPath\s*:\s*.*inset\(/, message: 'Avoid animating clipPath (use transform/opacity).' },
  { id: 'blur-anim', regex: /filter\s*:\s*['"]blur\([1-9]/, message: 'Avoid animating filter: blur() on WebView.' }
]

const warnings = [
  { id: 'legacy-back-listener', regex: /addEventListener\(\s*['"]nons-android-back['"]/, message: 'Migrate to useOverlayLayer() from @/motion.' }
]

const zIndexRules = [
  { id: 'raw-z-index', regex: /\bzIndex\s*:\s*\d+\b|\bz-\[\d+\]/, message: 'Use SURFACE_Z token from @/motion instead of raw z-index.' }
]
const zIndexTargets = new Set([
  'app/src/features/workspace/music-workspace.tsx'
])

let errors = 0
let warnCount = 0

for (const dir of CHECK_DIRS) {
  for (const file of walk(dir)) {
    const content = readFileSync(file, 'utf8')
    const rel = relative(process.cwd(), file).replace(/\\/g, '/')
    for (const rule of forbidden) {
      if (rule.regex.test(content)) {
        console.error(`[ERROR][${rule.id}] ${rel}: ${rule.message}`)
        errors++
      }
    }
    if (zIndexTargets.has(rel) || rel.startsWith('app/src/motion/')) {
      for (const rule of zIndexRules) {
        if (rule.regex.test(content)) {
          console.error(`[ERROR][${rule.id}] ${rel}: ${rule.message}`)
          errors++
        }
      }
    }
    for (const rule of warnings) {
      if (rule.regex.test(content)) {
        console.warn(`[WARN][${rule.id}] ${rel}: ${rule.message}`)
        warnCount++
      }
    }
  }
}

console.log(`Motion boundary check finished: ${errors} error(s), ${warnCount} warning(s).`)
process.exit(errors > 0 ? 1 : 0)
