import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  findTauriVersionMismatches,
  parseCargoLockVersions
} from '../../scripts/check-tauri-versions.mjs'

const cargoLock = `[[package]]
name = "tauri"
version = "2.13.1"

[[package]]
name = "tauri-plugin-dialog"
version = "2.9.0"
`

test('Tauri dependency check accepts the same major.minor across npm and Cargo', () => {
  const mismatches = findTauriVersionMismatches(
    [
      { name: '@tauri-apps/api', version: '2.13.0' },
      { name: '@tauri-apps/plugin-dialog', version: '2.9.0' },
      { name: '@tauri-apps/cli', version: '1.0.0' },
      { name: '@tauri-apps/plugin-process', version: '1.0.0' }
    ],
    cargoLock
  )
  assert.deepEqual(mismatches, [])
})

test('Tauri dependency check reports npm packages behind Cargo crates', () => {
  const mismatches = findTauriVersionMismatches(
    [
      { name: '@tauri-apps/api', version: '2.12.0' },
      { name: '@tauri-apps/plugin-dialog', version: '2.8.1' }
    ],
    cargoLock
  )
  assert.deepEqual(mismatches, [
    {
      packageName: '@tauri-apps/api',
      npmVersion: '2.12.0',
      crateName: 'tauri',
      crateVersions: ['2.13.1']
    },
    {
      packageName: '@tauri-apps/plugin-dialog',
      npmVersion: '2.8.1',
      crateName: 'tauri-plugin-dialog',
      crateVersions: ['2.9.0']
    }
  ])
})

test('Tauri dependency check accepts a matching minor when Cargo.lock has multiple versions', () => {
  const versions = parseCargoLockVersions(`[[package]]
name = "tauri"
version = "2.12.2"

[[package]]
name = "tauri"
version = "2.13.1"
`)
  assert.deepEqual(versions.get('tauri'), ['2.12.2', '2.13.1'])
  const mismatches = findTauriVersionMismatches(
    [{ name: '@tauri-apps/api', version: '2.13.0' }],
    `[[package]]
name = "tauri"
version = "2.12.2"

[[package]]
name = "tauri"
version = "2.13.1"
`
  )
  assert.deepEqual(mismatches, [])
})
