import { mkdir, readdir, writeFile } from 'node:fs/promises'
import { basename, join, resolve } from 'node:path'
import { formatErrors, validateAdapterManifest } from './manifest.mjs'
import { validId } from './util.mjs'

function adapterId(directory) {
  return basename(directory)
    .toLowerCase()
    .replace(/^nsa-/, '')
    .replace(/[^a-z0-9-]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .replace(/^[^a-z]+/, '')
}

export async function createAdapter(directory, options = {}) {
  const target = resolve(directory)
  const kind = options.kind === 'source' ? 'source' : 'provider'
  const id = options.id ?? adapterId(target)
  if (!validId(id) || id === 'local' || (kind === 'provider' && id === 'official')) {
    throw new Error(`适配器 id 无效：${id}，请使用 --id 指定 1 至 64 位小写字母、数字或连字符`)
  }
  const entries = await readdir(target).catch(() => [])
  if (entries.length) throw new Error(`目标目录不为空：${target}`)

  const displayName = options.name ?? id
  const description = options.description ?? `${displayName} QuickJS 音乐适配器`

  const manifest =
    kind === 'source'
      ? {
          version: '0.1.0',
          authors: [{ name: 'Your Name' }],
          repository: 'https://github.com/your-org/your-adapter',
          descriptor: {
            source: id,
            displayName,
            description,
            platforms: [id],
            contractVersion: 3,
            capabilities: ['search']
          },
          permissions: {
            state: false,
            credentials: false
          }
        }
      : {
          version: '0.1.0',
          authors: [{ name: 'Your Name' }],
          repository: 'https://github.com/your-org/your-adapter',
          resourceProvider: {
            id,
            displayName,
            description,
            contractVersion: 3,
            platforms: ['netease'],
            searchPlatforms: []
          },
          permissions: {
            state: false,
            credentials: false
          }
        }

  const errors = await validateAdapterManifest(manifest)
  if (errors.length) throw new Error(`模板 manifest 未通过校验：\n${formatErrors(errors)}`)

  await mkdir(join(target, 'src'), { recursive: true })
  await mkdir(join(target, 'tests'), { recursive: true })

  await writeFile(join(target, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`)
  await writeFile(
    join(target, 'package.json'),
    `${JSON.stringify(
      {
        name: `nsa-${id}`,
        version: '0.1.0',
        private: true,
        type: 'module',
        scripts: {
          build: 'nons-adapter build',
          validate: 'nons-adapter validate dist/manifest.json --root dist',
          test: 'node --test tests/*.test.mjs'
        },
        devDependencies: {
          '@nonsplayer/music-adapter-sdk': '^1.0.0'
        }
      },
      null,
      2
    )}\n`
  )
  await writeFile(
    join(target, 'tsconfig.json'),
    `${JSON.stringify(
      {
        compilerOptions: {
          target: 'ES2022',
          module: 'ESNext',
          moduleResolution: 'Bundler',
          strict: true,
          noEmit: true,
          skipLibCheck: true
        },
        include: ['src']
      },
      null,
      2
    )}\n`
  )
  await writeFile(join(target, '.gitignore'), 'node_modules\ndist\n*.zip\n')

  const indexTs =
    kind === 'source'
      ? `import {
  AdapterError,
  createCoverImage,
  defineMusicAdapter,
  type SourceDescriptor
} from '@nonsplayer/music-adapter-sdk'

const DESCRIPTOR: SourceDescriptor = {
  source: ${JSON.stringify(id)},
  displayName: ${JSON.stringify(displayName)},
  description: ${JSON.stringify(description)},
  platforms: [${JSON.stringify(id)}],
  contractVersion: 3,
  capabilities: ['search']
}

export default defineMusicAdapter({
  descriptor: DESCRIPTOR,
  async readTrack({ request }) {
    return {
      reference: request,
      title: 'Example Track',
      aliases: [],
      artist: 'Example Artist',
      artists: [{ name: 'Example Artist', reference: null }],
      album: 'Example Album',
      albumReference: null,
      durationMs: 180_000,
      cover: createCoverImage(''),
      associations: []
    }
  },
  async resolvePlayback() {
    throw new AdapterError('notFound', 'Implement playback resolution')
  },
  async business({ request }) {
    if (request.operation === 'search' && request.kind === 'track') {
      return {
        type: 'tracks',
        data: { items: [], nextCursor: null, total: 0, description: null }
      }
    }
    throw new AdapterError('unsupported')
  }
})
`
      : `import {
  AdapterError,
  defineResourceProvider,
  type ResourceProviderDescriptor
} from '@nonsplayer/music-adapter-sdk'

const DESCRIPTOR: ResourceProviderDescriptor = {
  id: ${JSON.stringify(id)},
  displayName: ${JSON.stringify(displayName)},
  description: ${JSON.stringify(description)},
  contractVersion: 3,
  platforms: ['netease'],
  searchPlatforms: []
}

export default defineResourceProvider({
  descriptor: DESCRIPTOR,
  async resolveResource({ request }) {
    void request
    throw new AdapterError('notFound', 'Implement audio resource resolution')
  }
})
`
  await writeFile(join(target, 'src/index.ts'), indexTs)

  const testSource = `import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import test from 'node:test'
import { loadAdapterInSandbox } from '@nonsplayer/music-adapter-sdk/testing'

test('bundled adapter responds to descriptor request in QuickJS-like sandbox', async () => {
  const source = await readFile(new URL('../dist/adapter.js', import.meta.url), 'utf8')
  const { api } = loadAdapterInSandbox(source)
  const method = ${JSON.stringify(kind === 'source' ? 'music.descriptor' : 'music.resource-descriptor')}
  const reply = await api.call(method, 'null')
  assert.equal(reply.status, 'ok')
})
`
  await writeFile(join(target, 'tests/contract.test.mjs'), testSource)
  return { target, id, kind }
}
