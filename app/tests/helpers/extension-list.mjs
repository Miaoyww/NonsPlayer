import { readFileSync } from 'node:fs'
import { runInNewContext } from './diagnostic-vm.mjs'
import ts from 'typescript'
import { Tabs } from '@base-ui/react/tabs'

export function loadExtensionList(modules) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../../src/features/settings/extensions/extension-list.tsx', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    {
      exports,
      URL,
      window: globalThis.window,
      require: (name) =>
        name === '@/components/ui/tabs' || name === '@/components/animate-ui/components/base/tabs'
          ? {
              Tabs: Tabs.Root,
              TabsList: Tabs.List,
              TabsTrigger: Tabs.Tab,
              TabsContent: Tabs.Panel,
              TabsTab: Tabs.Tab,
              TabsPanel: Tabs.Panel
            }
          : name === '@/lib/utils'
            ? { cn: (...values) => values.filter(Boolean).join(' ') }
            : name === '@/components/error-notice'
              ? (modules[name] ?? { ErrorNotice: ({ error }) => error ?? null })
              : modules[name]
    }
  )
  return exports
}

export function loadExtensionDialogs(modules) {
  const exports = {}
  runInNewContext(
    ts.transpileModule(
      readFileSync(
        new URL('../../src/features/settings/extensions/extension-dialogs.tsx', import.meta.url),
        'utf8'
      ),
      { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }
    ).outputText,
    {
      exports,
      URL,
      window: globalThis.window,
      require: (name) =>
        name === '@/lib/utils'
          ? { cn: (...values) => values.filter(Boolean).join(' ') }
          : modules[name]
    }
  )
  return exports
}
