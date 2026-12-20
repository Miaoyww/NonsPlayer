import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import { test } from 'node:test'
import ts from 'typescript'

const exports = {}
runInNewContext(
  ts.transpileModule(
    readFileSync(
      new URL('../src/features/library/shared/library-favorite.ts', import.meta.url),
      'utf8'
    ),
    { compilerOptions: { module: ts.ModuleKind.CommonJS } }
  ).outputText,
  {
    exports,
    require: () => ({
      onlineReference: (track) => track.reference
    })
  }
)

const reference = (id) => ({ source: 'netease', kind: 'track', id })
const track = (id) => ({ key: `netease:${id}`, title: id, reference: reference(id) })
const summary = {
  profile: { userId: '1', reference: { source: 'netease', id: '1' } },
  likedPlaylist: { kind: 'playlist', id: 'liked', trackCount: 20 },
  likedTracks: Array.from({ length: 12 }, (_, index) => track(String(index + 1))),
  likedError: null
}

test('unliking a featured track removes only that track and updates the shared card count', () => {
  const untouched = summary.likedTracks.filter((item) => item !== summary.likedTracks[2])
  const next = exports.applyFavoriteToSummary(summary, {
    source: 'netease',
    track: reference('3'),
    liked: false
  })
  assert.equal(next.likedPlaylist.trackCount, 19)
  assert.deepEqual(
    next.likedTracks.map((item) => item.key),
    untouched.map((item) => item.key)
  )
  untouched.forEach((item) => assert.ok(next.likedTracks.includes(item)))
})

test('liking a track outside the featured list refreshes the card count without refetching the list', () => {
  const next = exports.applyFavoriteToSummary(summary, {
    source: 'netease',
    track: reference('99'),
    liked: true
  })
  assert.equal(next.likedPlaylist.trackCount, 21)
  assert.equal(next.likedTracks, summary.likedTracks)
})

test('favorite updates remain isolated to their source', () => {
  assert.equal(
    exports.applyFavoriteToSummary(summary, {
      source: 'qqmusic',
      track: { source: 'qqmusic', kind: 'track', id: '3' },
      liked: false
    }),
    summary
  )
})
