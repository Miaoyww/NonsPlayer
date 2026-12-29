import { readFile } from 'node:fs/promises'
import { resolve } from 'node:path'
import { buildAdapter } from './build.mjs'
import { createAdapter } from './create.mjs'
import { formatErrors, validateAdapterManifest } from './manifest.mjs'

const HELP = `用法：
  nons-adapter create <目录> [--kind provider|source] [--id <id>] [--name <名称>] [--description <描述>]
  nons-adapter build [--project <目录>] [--entry <文件>] [--out <目录>] [--no-zip] [--no-typecheck]
  nons-adapter validate [manifest.json] [--root <目录>]`

function parseFlags(args) {
  const positional = []
  const flags = {}
  for (let i = 0; i < args.length; i++) {
    const arg = args[i]
    if (!arg.startsWith('--')) {
      positional.push(arg)
      continue
    }
    const key = arg.slice(2)
    if (key.startsWith('no-')) {
      flags[key.slice(3)] = false
    } else {
      const value = args[i + 1]
      if (value == null || value.startsWith('--')) throw new Error(`参数 --${key} 缺少值`)
      flags[key] = value
      i++
    }
  }
  return { positional, flags }
}

export async function run(argv, io = { out: console.log, err: console.error }) {
  const [command, ...rest] = argv
  if (!command || command === '-h' || command === '--help') {
    io.out(HELP)
    return 0
  }
  try {
    const { positional, flags } = parseFlags(rest)
    if (command === 'create') {
      if (!positional[0]) throw new Error('请指定目标目录')
      const result = await createAdapter(positional[0], {
        kind: flags.kind,
        id: flags.id,
        name: flags.name,
        description: flags.description
      })
      io.out(
        `已创建 ${result.kind === 'source' ? '平台' : '独立音源'}适配器 ${result.id}：${result.target}`
      )
      return 0
    }
    if (command === 'build') {
      const result = await buildAdapter({
        project: flags.project,
        entry: flags.entry,
        out: flags.out,
        zip: flags.zip,
        typecheck: flags.typecheck
      })
      io.out(`构建完成：${result.out}${result.zip ? `\n安装包：${result.zip}` : ''}`)
      return 0
    }
    if (command === 'validate') {
      const file = resolve(positional[0] ?? 'manifest.json')
      const manifest = JSON.parse(await readFile(file, 'utf8'))
      const errors = await validateAdapterManifest(manifest, {
        root: flags.root ? resolve(flags.root) : undefined
      })
      if (errors.length) {
        io.err(`Manifest 校验失败：\n${formatErrors(errors)}`)
        return 1
      }
      io.out('Manifest 校验通过')
      return 0
    }
    throw new Error(`未知命令：${command}\n${HELP}`)
  } catch (error) {
    io.err(error instanceof Error ? error.message : String(error))
    return 1
  }
}
