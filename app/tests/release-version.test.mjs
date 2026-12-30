import assert from 'node:assert/strict'
import { test } from 'node:test'
import {
  normalizeLayout,
  updateCargoLock,
  updateCargoToml,
  updateEditorHtml,
  updateHeaderSvg
} from '../../scripts/release-version.mjs'

test('release version updates are idempotent when Cargo files already match', () => {
  const manifest =
    '[package]\r\nname = "nons"\r\ndefault-run = "Nons"\r\nversion = "1.12.0"\r\n\r\n[lib]\r\nname = "nons_lib"\r\n'
  assert.equal(updateCargoToml(manifest, '1.12.0'), manifest)
  assert.match(updateCargoToml(manifest, '1.12.1'), /^version = "1\.12\.1"$/m)

  const lock = '[[package]]\r\nname = "nons"\r\nversion = "1.12.0"\r\ndependencies = [\r\n]\r\n'
  assert.equal(updateCargoLock(lock, '1.12.0'), lock)
  assert.match(updateCargoLock(lock, '1.12.1'), /^version = "1\.12\.1"$/m)
})

test('release version rejects a Cargo manifest without a package version', () => {
  assert.throws(() => updateCargoToml('[package]\nname = "nons"\n', '1.12.0'), /缺少 version/)
})

test('normalizeLayout maps aliases and rejects unknown values', () => {
  assert.equal(normalizeLayout('double'), 'double')
  assert.equal(normalizeLayout('2'), 'double')
  assert.equal(normalizeLayout('single'), 'single-library')
  assert.equal(normalizeLayout('1'), 'single-library')
  assert.equal(normalizeLayout('single-lyric'), 'single-lyric')
  assert.throws(() => normalizeLayout('triple'), /不支持的头图布局/)
})

test('updateHeaderSvg and updateEditorHtml switch between single and double layouts', () => {
  const svg = [
    '<svg xmlns="http://www.w3.org/2000/svg">',
    '<title id="title">old</title>',
    '<desc id="desc">old</desc>',
    '<text id="version">v1.0.0</text>',
    '<text id="subtitle">old</text>',
    '<text id="platform">old</text>',
    '<text id="release-kind">old</text>',
    '<g id="music-art" data-layout="double">',
    '<g id="art-double"></g>',
    '<g id="art-single-library" display="none"></g>',
    '<g id="art-single-lyric" display="none"></g>',
    '</g></svg>'
  ].join('\n')
  const html = [
    '<input id="edit-version" value="v1.0.0" />',
    '<input id="edit-subtitle" value="old" />',
    '<input id="edit-platform" value="old" />',
    '<input id="edit-release-kind" value="old" />',
    '<select id="edit-layout">',
    '<option value="double" selected>double</option>',
    '<option value="single-library">single</option>',
    '<option value="single-lyric">lyric</option>',
    '</select>',
    svg
  ].join('\n')

  const values = {
    displayVersion: 'v2.0.0',
    subtitle: '测试更新',
    platform: 'Windows',
    releaseKind: '重大版本更新',
    layout: 'single'
  }
  const nextSvg = updateHeaderSvg(svg, values)
  assert.match(nextSvg, /data-layout="single-library"/)
  assert.match(nextSvg, /<g id="art-double" display="none">/)
  assert.match(nextSvg, /<g id="art-single-library">/)
  assert.match(nextSvg, /<g id="art-single-lyric" display="none">/)

  const nextHtml = updateEditorHtml(html, { ...values, layout: 'single-lyric' })
  assert.match(nextHtml, /<option value="single-lyric" selected>lyric<\/option>/)
  assert.doesNotMatch(nextHtml, /<option value="double" selected>/)
  assert.match(nextHtml, /data-layout="single-lyric"/)
  assert.match(nextHtml, /<g id="art-single-lyric">/)
})
