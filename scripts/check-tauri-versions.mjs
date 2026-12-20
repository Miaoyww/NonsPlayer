#!/usr/bin/env node
// 校验 @tauri-apps 前端包与 Cargo.lock 中对应 Rust crate 的 major.minor 一致。
import { readFile } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import process from 'node:process'

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..')

function crateForPackage(name) {
  if (name === '@tauri-apps/api') return 'tauri'
  const match = /^@tauri-apps\/plugin-([a-z0-9-]+)$/.exec(name)
  return match ? `tauri-plugin-${match[1]}` : undefined
}

function majorMinor(version) {
  const match = /^(\d+)\.(\d+)/.exec(version.trim())
  return match ? `${match[1]}.${match[2]}` : undefined
}

function parseJson(source) {
  return JSON.parse(source.replace(/^\uFEFF/, ''))
}

export function parseCargoLockVersions(source) {
  const versions = new Map()
  for (const block of source.split('[[package]]').slice(1)) {
    const name = /^name = "([^"]+)"\r?$/m.exec(block)?.[1]
    const version = /^version = "([^"]+)"\r?$/m.exec(block)?.[1]
    if (!name || !version) continue
    const list = versions.get(name) ?? []
    if (!list.includes(version)) list.push(version)
    versions.set(name, list)
  }
  return versions
}

export function findTauriVersionMismatches(npmPackages, cargoLockSource) {
  const crates = parseCargoLockVersions(cargoLockSource)
  const mismatches = []
  for (const { name, version } of npmPackages) {
    const crateName = crateForPackage(name)
    if (!crateName) continue
    const crateVersions = crates.get(crateName)
    if (!crateVersions?.length) continue
    const npmMinor = majorMinor(version)
    if (crateVersions.some((crateVersion) => majorMinor(crateVersion) === npmMinor)) continue
    mismatches.push({ packageName: name, npmVersion: version, crateName, crateVersions })
  }
  return mismatches
}

export async function readInstalledTauriPackages(root = ROOT) {
  const appDir = join(root, 'app')
  const manifest = parseJson(await readFile(join(appDir, 'package.json'), 'utf8'))
  const names = new Set([
    ...Object.keys(manifest.dependencies ?? {}),
    ...Object.keys(manifest.devDependencies ?? {})
  ])
  const packages = []
  for (const name of [...names].filter((value) => crateForPackage(value))) {
    const path = join(appDir, 'node_modules', ...name.split('/'), 'package.json')
    let source
    try {
      source = await readFile(path, 'utf8')
    } catch (error) {
      if (error.code === 'ENOENT')
        throw new Error(`找不到已安装的 ${name}，请先运行 pnpm --dir app install`)
      throw error
    }
    packages.push({ name, version: parseJson(source).version })
  }
  return packages
}

export async function verifyTauriVersionAlignment(root = ROOT) {
  const [npmPackages, cargoLock] = await Promise.all([
    readInstalledTauriPackages(root),
    readFile(join(root, 'app/src-tauri/Cargo.lock'), 'utf8')
  ])
  const mismatches = findTauriVersionMismatches(npmPackages, cargoLock)
  if (mismatches.length > 0) {
    const details = mismatches.map(({ packageName, npmVersion, crateName, crateVersions }) => {
      const expected = majorMinor(crateVersions[crateVersions.length - 1])
      return `  ${packageName} ${npmVersion} ↔ ${crateName} ${crateVersions.join(' / ')}（需要 ${expected}.x）`
    })
    throw new Error(
      `Tauri 前端依赖与 Rust crate 的 major.minor 不一致，构建会被 Tauri CLI 拒绝：\n${details.join('\n')}\n请更新 app/package.json 中对应依赖并运行 pnpm --dir app install，或调整 Cargo.lock 使两者保持同一 major.minor。`
    )
  }
  return npmPackages
}

async function main() {
  const packages = await verifyTauriVersionAlignment()
  console.log(
    `Tauri 依赖版本一致：${packages.map(({ name, version }) => `${name} ${version}`).join('，')}`
  )
}

const isMain = process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href
if (isMain) {
  main().catch((error) => {
    console.error(error.message)
    process.exitCode = 1
  })
}
