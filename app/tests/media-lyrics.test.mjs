import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'
import { parseQrc } from '@applemusic-like-lyrics/lyric'

const exports = {}
runInNewContext(
  ts.transpileModule(
    readFileSync(new URL('../src/features/lyrics/media-lyric-lines.ts', import.meta.url), 'utf8'),
    { compilerOptions: { module: ts.ModuleKind.CommonJS } }
  ).outputText,
  { exports }
)
test('AMLL timed lines preserve text and auxiliary lyrics in the native payload', () => {
  const fixture = JSON.parse(readFileSync(new URL('./fixtures/qrc.json', import.meta.url), 'utf8'))
  const lines = parseQrc(fixture.main)
  lines[0].translatedLyric = '  translation  '
  lines[0].romanLyric = ' romanization '
  const value = exports.mediaLyricLines(lines)
  assert.equal(value[0].text, 'Hello world')
  assert.equal(value[0].translation, 'translation')
  assert.equal(value[0].romanization, 'romanization')
  assert.equal(value[0].startTime, 1000)
  assert.equal(value[0].endTime, 2000)
})
test('background lines do not replace the main line; fractional times become native milliseconds', () => {
  const lines = parseQrc('[1000,500]Main(1000,500)\n[1100,500]Background(1100,500)')
  lines[1].isBG = true
  lines[0].startTime += 0.5
  lines[0].endTime += 0.5
  const value = exports.mediaLyricLines(lines)
  assert.equal(value.length, 1)
  assert.equal(value[0].text, 'Main')
  assert.equal(value[0].startTime, 1000)
  assert.equal(value[0].endTime, 1500)
})

test('findLyricTextAt matches active lines, clears gaps, and applies offsets with zero clamping', () => {
  const lines = [
    { startTime: 1000, endTime: 2500, text: 'First' },
    { startTime: 4000, endTime: 6000, text: 'Second' }
  ]
  assert.equal(exports.findLyricTextAt(lines, 500), '')
  assert.equal(exports.findLyricTextAt(lines, 1000), 'First')
  assert.equal(exports.findLyricTextAt(lines, 2499), 'First')
  assert.equal(exports.findLyricTextAt(lines, 2500), '')
  assert.equal(exports.findLyricTextAt(lines, 3500), '')
  assert.equal(exports.findLyricTextAt(lines, 4000), 'Second')
  assert.equal(exports.findLyricTextAt(lines, 6000), '')
  assert.equal(exports.findLyricTextAt(lines, Number.NaN), '')
  assert.equal(exports.findLyricTextAt([], 1500), '')
  assert.equal(exports.findLyricTextAt(lines, 1500, 500), 'First')
  assert.equal(exports.findLyricTextAt(lines, 1499, 500), '')
  assert.equal(exports.findLyricTextAt(lines, 3000, 500), '')
  assert.equal(exports.findLyricTextAt(lines, 0, -1500), 'First')
})

test('findLyricTextAt keeps the previous line across short pauses and clears intros and long interludes', () => {
  const lines = [
    { startTime: 2000, endTime: 4000, text: 'First' },
    { startTime: 5500, endTime: 7000, text: 'Second' },
    { startTime: 12000, endTime: 14000, text: 'Third' }
  ]
  assert.equal(exports.findLyricTextAt(lines, 500, 0, 3000), '')
  assert.equal(exports.findLyricTextAt(lines, 4800, 0, 3000), 'First')
  assert.equal(exports.findLyricTextAt(lines, 5499, 0, 3000), 'First')
  assert.equal(exports.findLyricTextAt(lines, 7500, 0, 3000), '')
  assert.equal(exports.findLyricTextAt(lines, 11000, 0, 3000), '')
  assert.equal(exports.findLyricTextAt(lines, 15500, 0, 3000), 'Third')
  assert.equal(exports.findLyricTextAt(lines, 17000, 0, 3000), '')
})
