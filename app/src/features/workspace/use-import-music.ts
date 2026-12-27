import { useCallback, useState, type RefObject } from 'react'
import { open } from '@tauri-apps/plugin-dialog'
import { reportCaughtError } from '@/lib/diagnostics'
import { nativeCall } from '@/lib/player'
import type { MusicView } from './music-navigation'

interface ImportReport {
  imported: number
  skipped: number
  errors: string[]
}

const AUDIO_EXTENSIONS = [
  'mp3',
  'flac',
  'wav',
  'm4a',
  'aac',
  'ogg',
  'opus',
  'aiff',
  'ape',
  'wv',
  'ncm',
  'cue'
]

export function useImportMusic({
  viewRef,
  navigate,
  onError,
  onNotice,
  clearNotice,
  onRefresh
}: {
  viewRef: RefObject<MusicView>
  navigate: (view: MusicView) => void
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
  clearNotice: () => void
  onRefresh: () => void
}) {
  const [importing, setImporting] = useState(false)

  const importMusic = useCallback(
    async (directory: boolean) => {
      clearNotice()
      try {
        const selected = await open({
          directory,
          multiple: !directory,
          title: directory ? '导入音乐目录' : '打开音乐文件',
          filters: directory ? undefined : [{ name: '音频', extensions: AUDIO_EXTENSIONS }]
        })
        if (!selected) return
        setImporting(true)
        const report = await nativeCall<ImportReport>('import_music', {
          paths: Array.isArray(selected) ? selected : [selected]
        })
        onNotice(
          `已导入 ${report.imported} 首音乐${report.skipped ? `，跳过 ${report.skipped} 个无法读取的文件` : ''}。`
        )
        if (report.errors.length) onError(report.errors.join('；'))
        if (viewRef.current === 'local') onRefresh()
        else navigate('local')
      } catch (cause) {
        reportCaughtError('app/src/features/workspace/use-import-music.ts', cause)
        onError(cause)
      } finally {
        setImporting(false)
      }
    },
    [clearNotice, navigate, onError, onNotice, onRefresh, viewRef]
  )

  return { importing, importMusic }
}
