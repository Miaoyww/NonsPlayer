import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import ts from 'typescript'

function loadUtils() {
  const source = readFileSync(
    new URL('../src/features/queue/queue-command-utils.ts', import.meta.url),
    'utf8'
  )
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS }
  })
  const exports = {}
  new Function('exports', outputText)(exports)
  return exports
}

const utils = loadUtils()

test('filterQueueEntries matches title, aliases, artist, and album while preserving queue indices', () => {
  const queue = [
    { key: '1', title: 'First', artist: 'Alpha', album: 'One', durationMs: 120000 },
    {
      key: '2',
      title: '白夜にて',
      aliases: ['At the midnight sun'],
      artist: 'Albemuth',
      album: 'Moon',
      durationMs: 240000
    },
    { key: '1', title: 'First', artist: 'Alpha', album: 'One', durationMs: 120000 }
  ]

  assert.deepEqual(
    utils.filterQueueEntries(queue, '').map((m) => m.index),
    [0, 1, 2]
  )
  assert.deepEqual(
    utils.filterQueueEntries(queue, ' midnight ').map((m) => m.index),
    [1]
  )
  assert.deepEqual(
    utils.filterQueueEntries(queue, 'MOON').map((m) => m.index),
    [1]
  )
  assert.deepEqual(
    utils.filterQueueEntries(queue, 'alpha').map((m) => m.index),
    [0, 2]
  )
})

test('computeReorderTargetIndex maps pre-removal slots to exact post-removal indices', () => {
  // Moving item 0 down in [A, B, C]
  assert.equal(utils.computeReorderTargetIndex(0, 0, 3), 0)
  assert.equal(utils.computeReorderTargetIndex(0, 1, 3), 0)
  assert.equal(utils.computeReorderTargetIndex(0, 2, 3), 1)
  assert.equal(utils.computeReorderTargetIndex(0, 3, 3), 2)

  // Moving item 2 up in [A, B, C]
  assert.equal(utils.computeReorderTargetIndex(2, 0, 3), 0)
  assert.equal(utils.computeReorderTargetIndex(2, 1, 3), 1)
  assert.equal(utils.computeReorderTargetIndex(2, 2, 3), 2)
  assert.equal(utils.computeReorderTargetIndex(2, 3, 3), 2)

  // Clamping edge cases
  assert.equal(utils.computeReorderTargetIndex(0, -5, 3), 0)
  assert.equal(utils.computeReorderTargetIndex(0, 99, 3), 2)
  assert.equal(utils.computeReorderTargetIndex(0, 0, 1), 0)
})

test('nextFocusedIndex wraps around cleanly', () => {
  assert.equal(utils.nextFocusedIndex(0, -1, 4), 3)
  assert.equal(utils.nextFocusedIndex(3, 1, 4), 0)
  assert.equal(utils.nextFocusedIndex(1, 1, 4), 2)
  assert.equal(utils.nextFocusedIndex(0, 1, 0), 0)
})

test('formatQueueDuration formats seconds, minutes, and hours', () => {
  assert.equal(utils.formatQueueDuration([{ durationMs: 45000 }]), '45 秒')
  assert.equal(
    utils.formatQueueDuration([{ durationMs: 180000 }, { durationMs: 240000 }]),
    '7 分钟'
  )
  assert.equal(
    utils.formatQueueDuration([{ durationMs: 3600000 }, { durationMs: 120000 }]),
    '1 小时 2 分钟'
  )
  assert.equal(utils.formatQueueDuration([{ durationMs: 3600000 }]), '1 小时')
})
