import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { runInNewContext } from './helpers/diagnostic-vm.mjs'
import ts from 'typescript'

function loadPlayer() {
  const exports = {}
  const store = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../src/features/playback/state/player-store.ts', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS } }
    ).outputText,
    { exports: store }
  )
  runInNewContext(
    ts.transpileModule(readFileSync(new URL('../src/lib/player.ts', import.meta.url), 'utf8'), {
      compilerOptions: { module: ts.ModuleKind.CommonJS }
    }).outputText,
    {
      exports,
      require: (name) =>
        name === '@/lib/platform'
          ? { isAndroid: () => false }
          : name === '@/features/music/scoped-query'
            ? { ScopedMusicQueries: class {} }
            : name === '@/features/playback/state/player-store'
              ? store
              : {}
    }
  )
  return exports
}

test('errorText maps known codes and reads structured messages', () => {
  const { errorText } = loadPlayer()
  assert.equal(
    errorText({ code: 'sourceUnavailable', message: '来源错误' }),
    '音乐来源已停用或不可用'
  )
  assert.equal(errorText({ code: 'cancelled', message: '已取消识别' }), '音乐请求已取消')
  assert.equal(
    errorText({ code: 'rateLimited', retryAfterMs: 1417 }),
    '操作过于频繁，请 2 秒后重试'
  )
  assert.equal(errorText({ code: 'rateLimited', retryAfterMs: null }), '音乐来源繁忙，请稍后重试')
  assert.equal(errorText({ code: 'exception', message: '未能识别当前片段' }), '未能识别当前片段')
  assert.equal(errorText('封面文件过大'), '封面文件过大')
  assert.equal(errorText(new Error('timeout')), 'timeout')
})
