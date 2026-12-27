import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import ts from 'typescript'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'

function deferred() {
  let resolve
  let reject
  const promise = new Promise((done, fail) => {
    resolve = done
    reject = fail
  })
  return { promise, resolve, reject }
}

function loadSettingsStore({
  tauri = true,
  injected,
  legacyStorage = {},
  onSnapshot,
  onImportLegacy,
  onPatch
} = {}) {
  const source = readFileSync(new URL('../src/lib/settings-store.ts', import.meta.url), 'utf8')
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS }
  })
  const exports = {}
  const diagnostics = []
  const caught = []
  const storageMap = new Map(Object.entries(legacyStorage))
  const localStorage = {
    get length() {
      return storageMap.size
    },
    key: (index) => [...storageMap.keys()][index] ?? null,
    getItem: (key) => storageMap.get(key) ?? null,
    setItem: (key, value) => storageMap.set(key, String(value)),
    removeItem: (key) => storageMap.delete(key)
  }
  let eventListener
  let snapshotCalls = 0
  const sandbox = {
    exports,
    localStorage,
    __NONS_INITIAL_SETTINGS__: injected,
    require(name) {
      if (name === '@tauri-apps/api/core') return { isTauri: () => tauri }
      if (name === 'react') return { useSyncExternalStore: (_sub, getSnapshot) => getSnapshot() }
      if (name === '@/lib/diagnostics')
        return {
          reportDiagnostic: (entry) => diagnostics.push(entry),
          reportCaughtError: (op, cause, extra) => caught.push({ op, cause, extra })
        }
      if (name === '@/lib/ipc')
        return {
          ipc: {
            settingsSnapshot: () => {
              snapshotCalls += 1
              return onSnapshot ? onSnapshot() : Promise.resolve({})
            },
            settingsImportLegacy: (entries) =>
              onImportLegacy ? onImportLegacy(entries) : Promise.resolve(0),
            settingsPatch: (patch) => (onPatch ? onPatch(patch) : Promise.resolve(patch))
          },
          ipcEvents: {
            settingsChangedEvent: {
              listen: async (fn) => {
                eventListener = fn
                return () => {
                  eventListener = undefined
                }
              }
            }
          }
        }
      return {}
    }
  }
  sandbox.globalThis = sandbox
  runInNewContext(outputText, sandbox)
  return {
    store: exports,
    sandbox,
    diagnostics,
    caught,
    storageMap,
    getSnapshotCalls: () => snapshotCalls,
    emitChanged: (patch) => eventListener?.({ payload: { patch } })
  }
}

test('desktop injection hydrates synchronously, removes global payload, and mounts without IPC wait', async () => {
  const { store, sandbox, diagnostics, getSnapshotCalls } = loadSettingsStore({
    tauri: true,
    injected: {
      'nons-welcome-completed-v1': 'true',
      'nons-theme': 'dark'
    }
  })

  assert.equal(store.getSettingsStatus(), 'ready')
  assert.equal(store.isSettingsInitialized(), true)
  assert.equal(store.getSetting('nons-welcome-completed-v1'), 'true')
  assert.equal(store.getSetting('nons-theme'), 'dark')
  assert.equal(sandbox.__NONS_INITIAL_SETTINGS__, undefined)
  assert.equal(diagnostics.length, 0)

  let mountedSync = false
  store.mountWithSettings(() => {
    mountedSync = true
  })
  assert.equal(mountedSync, true)
  await store.initializeSettingsStore()
  assert.equal(getSnapshotCalls(), 0)
})

test('reading before ready in Tauri emits a deduplicated warn diagnostic', () => {
  const { store, diagnostics } = loadSettingsStore({ tauri: true })
  assert.equal(store.getSettingsStatus(), 'idle')
  assert.equal(store.getSetting('nons-theme'), null)
  assert.equal(store.getSetting('nons-theme'), null)
  assert.equal(diagnostics.length, 1)
  assert.equal(diagnostics[0].level, 'warn')
  assert.equal(diagnostics[0].operation, 'settings.read_before_ready')
})

test('in-flight local patches and cross-window events are not overwritten by a stale snapshot', async () => {
  const snapshotGate = deferred()
  const { store, emitChanged } = loadSettingsStore({
    tauri: true,
    onSnapshot: () => snapshotGate.promise
  })

  const init = store.initializeSettingsStore()
  assert.equal(store.getSettingsStatus(), 'loading')
  await Promise.resolve()

  // Local patch and cross-window event arrive while snapshot IPC is still pending.
  void store.setSetting('nons-theme', 'light')
  emitChanged({ 'nons-welcome-completed-v1': 'true' })

  // Older snapshot returns stale theme and missing welcome key.
  snapshotGate.resolve({
    'nons-theme': 'dark',
    'nons-glass-effect': 'off'
  })
  await init

  assert.equal(store.getSettingsStatus(), 'ready')
  assert.equal(store.getSetting('nons-theme'), 'light')
  assert.equal(store.getSetting('nons-welcome-completed-v1'), 'true')
  assert.equal(store.getSetting('nons-glass-effect'), 'off')
})

test('snapshot IPC failure transitions status to error instead of ready', async () => {
  const { store, caught } = loadSettingsStore({
    tauri: true,
    onSnapshot: () => Promise.reject(new Error('sqlite busy'))
  })

  let mounted = false
  store.mountWithSettings(() => {
    mounted = true
  })
  await store.initializeSettingsStore()
  await Promise.resolve()

  assert.equal(mounted, true)
  assert.equal(store.getSettingsStatus(), 'error')
  assert.equal(store.isSettingsInitialized(), false)
  assert.equal(
    caught.some((item) => item.op === 'settings.snapshot'),
    true
  )
})
