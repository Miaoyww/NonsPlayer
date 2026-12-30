import assert from 'node:assert/strict'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'
import { run } from '../lib/cli.mjs'
import { validateAdapterManifest } from '../lib/manifest.mjs'
import {
  AdapterError,
  createCoverImage,
  defineMusicAdapter,
  defineResourceProvider,
  normalizeErrorCode,
  readChunkedState,
  reportDiagnostic,
  reportDiagnosticEvent,
  writeChunkedState
} from '../src/index.mjs'
import {
  createAdapterTestHost,
  jsonResponse,
  loadAdapterInSandbox,
  MockNonsHostError
} from '../testing/index.mjs'

test('manifest validation accepts both WASM and QuickJS entries and optional permissions.system', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'nons-adapter-sdk-'))
  try {
    const providerManifest = {
      version: '1.0.0',
      authors: [{ name: 'Nons' }],
      repository: 'https://github.com/NonsPlayer/example',
      resourceProvider: {
        id: 'demo-audio',
        displayName: 'Demo Audio',
        contractVersion: 3,
        platforms: ['netease'],
        searchPlatforms: ['netease']
      },
      permissions: {
        state: true,
        credentials: false
      }
    }
    await writeFile(join(dir, 'manifest.json'), JSON.stringify(providerManifest))
    await writeFile(join(dir, 'adapter.js'), 'module.exports = { call() { return "{}"; } };')

    assert.deepEqual(await validateAdapterManifest(providerManifest, { root: dir }), [])

    // Invalid searchPlatforms outside platforms
    const badSearch = structuredClone(providerManifest)
    badSearch.resourceProvider.searchPlatforms = ['qqmusic']
    assert.ok((await validateAdapterManifest(badSearch)).length > 0)

    // Invalid credentials on provider
    const badCreds = structuredClone(providerManifest)
    badCreds.permissions.credentials = true
    assert.ok((await validateAdapterManifest(badCreds)).length > 0)
  } finally {
    await rm(dir, { recursive: true, force: true })
  }
})

test('runtime helpers handle envelopes, errors, and chunked state', async () => {
  const host = createAdapterTestHost({
    permissions: { state: true, credentials: false }
  })
  const restore = host.installGlobal()
  try {
    assert.equal(
      normalizeErrorCode(new MockNonsHostError('timeout', 'HTTP 请求超时')),
      'deadlineExceeded'
    )
    assert.equal(normalizeErrorCode(new MockNonsHostError('cancelled', '已取消')), 'cancelled')
    assert.equal(normalizeErrorCode(new AdapterError('notFound')), 'notFound')

    const provider = defineResourceProvider({
      descriptor: {
        id: 'demo',
        displayName: 'Demo',
        contractVersion: 3,
        platforms: ['netease'],
        searchPlatforms: []
      },
      async resolveResource({ request }) {
        return {
          metadata: {
            actualQuality: request.preferredQuality,
            extent: { kind: 'full' },
            expiresAtMs: null
          },
          url: 'https://cdn.example/song.flac',
          headers: []
        }
      }
    })
    const descReply = await provider.call('music.resource-descriptor', 'null')
    assert.equal(descReply.status, 'ok')
    assert.equal(descReply.data.id, 'demo')

    const adapter = defineMusicAdapter({
      descriptor: {
        source: 'demo',
        displayName: 'Demo',
        contractVersion: 3,
        capabilities: []
      },
      async readTrack({ request }) {
        return {
          reference: request,
          title: 'Song',
          aliases: [],
          artist: 'Artist',
          artists: [],
          album: 'Album',
          albumReference: null,
          durationMs: 120000,
          cover: createCoverImage(''),
          associations: []
        }
      },
      async resolvePlayback() {
        throw new AdapterError('regionRestricted')
      }
    })
    const playReply = await adapter.call(
      'music.resolve-playback',
      JSON.stringify({
        request: {
          track: { source: 'demo', kind: 'track', id: '1' },
          preferredQuality: 'lossless',
          allowDowngrade: true
        },
        session: { source: 'demo', account: null, generation: 1 },
        adapterGeneration: 1
      })
    )
    assert.equal(playReply.status, 'error')
    assert.equal(playReply.data.code, 'regionRestricted')

    const payload = {
      items: Array.from({ length: 50 }, (_, i) => ({ id: i, text: 'x'.repeat(100) }))
    }
    assert.equal(await writeChunkedState('k', payload, { maxChunkBytes: 1024, maxChunks: 8 }), true)
    assert.deepEqual(await readChunkedState('k', { maxChunks: 8 }), payload)

    await reportDiagnostic('resolve', 'network', 'warn')
    await reportDiagnosticEvent({
      level: 'info',
      operation: 'report.upload',
      ok: true,
      message: 'event=Ended outcome=accepted'
    })
    assert.equal(host.hostCalls.length, 2)
    assert.equal(host.hostCalls[0].operation, 'diagnostic.report')
    assert.deepEqual(JSON.parse(host.hostCalls[0].args), {
      stage: 'resolve',
      class: 'warn',
      code: 'network'
    })
    assert.equal(host.hostCalls[1].operation, 'diagnostic.report')
    assert.deepEqual(JSON.parse(host.hostCalls[1].args), {
      level: 'info',
      operation: 'report.upload',
      ok: true,
      message: 'event=Ended outcome=accepted'
    })
  } finally {
    restore()
  }
})

test('sandbox enforces QuickJS globals (no Buffer/process) and state quotas', async () => {
  const script = `
    module.exports = {
      async call(method) {
        if (method === 'check') {
          const res = await fetch('https://api.example/ping');
          const body = await res.json();
          return {
            status: 'ok',
            data: {
              pong: body.pong,
              hasBuffer: typeof Buffer !== 'undefined',
              hasProcess: typeof process !== 'undefined',
              uuid: crypto.randomUUID(),
              b64: atob(btoa('hello'))
            }
          };
        }
        return { status: 'error', data: { code: 'unsupported', retryAfterMs: null } };
      }
    };
  `
  const sandbox = loadAdapterInSandbox(script, {
    http: async () => jsonResponse({ pong: true })
  })
  try {
    const res = await sandbox.api.call('check')
    assert.equal(res.status, 'ok')
    assert.equal(res.data.pong, true)
    assert.equal(res.data.hasBuffer, false)
    assert.equal(res.data.hasProcess, false)
    assert.equal(res.data.b64, 'hello')
    assert.equal(sandbox.leakedTimerCount(), 0)

    await assert.rejects(
      () => sandbox.host.nonsHost.stateSet('too-big', 'a'.repeat(9000)),
      (err) => err && err.code === 'invalidData'
    )
  } finally {
    sandbox.dispose()
  }
})

test('CLI create + build + validate produces working single-file QuickJS bundle', async () => {
  const root = await mkdtemp(join(tmpdir(), 'nons-adapter-cli-'))
  try {
    const project = join(root, 'demo-audio')
    const logs = []
    const errs = []
    const io = { out: (m) => logs.push(m), err: (m) => errs.push(m) }

    assert.equal(
      await run(['create', project, '--kind', 'provider', '--name', 'Demo'], io),
      0,
      errs.join('\n')
    )
    // Point src/index.ts to the local workspace SDK so no external registry install is needed in unit test
    const entryPath = join(project, 'src/index.ts')
    const sdkEntry = new URL('../src/index.mjs', import.meta.url).href
    const orig = await readFile(entryPath, 'utf8')
    await writeFile(entryPath, orig.replace('@nonsplayer/music-adapter-sdk', sdkEntry))

    assert.equal(
      await run(['build', '--project', project, '--no-typecheck'], io),
      0,
      errs.join('\n')
    )
    assert.equal(
      await run(
        ['validate', join(project, 'dist/manifest.json'), '--root', join(project, 'dist')],
        io
      ),
      0,
      errs.join('\n')
    )

    const bundle = await readFile(join(project, 'dist/adapter.js'), 'utf8')
    const sandbox = loadAdapterInSandbox(bundle)
    try {
      const desc = await sandbox.api.call('music.resource-descriptor', 'null')
      assert.equal(desc.status, 'ok')
      assert.equal(desc.data.id, 'demo-audio')
    } finally {
      sandbox.dispose()
    }
  } finally {
    await rm(root, { recursive: true, force: true })
  }
})
