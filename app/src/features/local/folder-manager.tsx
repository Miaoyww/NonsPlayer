import { MOTION_EASE, OVERLAY_PRIORITY, useMotionPolicy, useOverlayLayer } from '@/motion'
import { AnimatePresence, motion } from 'motion/react'
import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { TextSkeleton } from '@/components/music/loading'
import { useCallback, useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { open } from '@tauri-apps/plugin-dialog'
import { Folder, FolderCog, Plus, RefreshCw, Sparkles, Trash2 } from 'lucide-react'
import { nativeCall, errorText } from '@/lib/player'
import { isAndroid } from '@/lib/platform'
import { Button } from '@/components/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger
} from '@/components/ui/dialog'

interface MusicFolder {
  path: string
  name: string
  tracks: number
  scanning: boolean
  error?: string
}
interface DuplicateGroup {
  title: string
  artist: string
  keepPath: string
  duplicateCount: number
  removableBytes: number
  hasSaf: boolean
}
interface DuplicateReport {
  groupCount: number
  duplicateCount: number
  removableBytes: number
  skippedSaf: number
  groups: DuplicateGroup[]
}
interface DedupeSummary {
  removed: number
  freedBytes: number
  skippedSaf: number
}
function formatMib(bytes: number) {
  return `${(bytes / 1048576).toFixed(1)} MiB`
}
export function FolderManager({
  onImport,
  importing = false
}: {
  onImport?: () => void
  importing?: boolean
} = {}) {
  const { mode: motionMode } = useMotionPolicy()
  const [opened, setOpened] = useState(false)
  const [folders, setFolders] = useState<MusicFolder[]>([])
  const [duplicates, setDuplicates] = useState<DuplicateReport | null>(null)
  const [checkingDuplicates, setCheckingDuplicates] = useState(false)
  const [dedupeNotice, setDedupeNotice] = useState<string>()
  const [loading, setLoading] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string>()
  const serial = useRef(0)
  const checkDuplicates = useCallback(async () => {
    if (!isTauri()) return
    setCheckingDuplicates(true)
    try {
      const report = await nativeCall<DuplicateReport>('check_local_duplicates')
      setDuplicates(report)
    } catch (cause) {
      reportCaughtError('app/src/features/local/folder-manager.tsx', cause)
      setError(errorText(cause))
    } finally {
      setCheckingDuplicates(false)
    }
  }, [])
  const reload = useCallback(async () => {
    if (!isTauri()) return
    const generation = ++serial.current
    try {
      const value = await nativeCall<MusicFolder[]>('music_folders')
      if (generation === serial.current) setFolders(value)
    } catch (cause) {
      reportCaughtError('app/src/features/local/folder-manager.tsx', cause)

      if (generation === serial.current) setError(errorText(cause))
    }
  }, [])
  useOverlayLayer({
    id: 'folder-manager-dialog',
    active: opened,
    priority: OVERLAY_PRIORITY.dialog,
    onDismiss: () => setOpened(false)
  })
  useEffect(() => {
    if (!opened) return
    let disposed = false
    let stop: (() => void) | undefined
    setLoading(true)
    setDedupeNotice(undefined)
    void reload().finally(() => {
      if (!disposed) setLoading(false)
    })
    void checkDuplicates()
    if (isTauri())
      void listen('local-library-updated', () => {
        void reload()
        void checkDuplicates()
      })
        .then((fn) => {
          if (disposed) fn()
          else stop = fn
        })
        .catch((cause) => {
          reportCaughtError('app/src/features/local/folder-manager.tsx', cause)
          return setError(errorText(cause))
        })
    return () => {
      disposed = true
      serial.current++
      stop?.()
    }
  }, [opened, reload, checkDuplicates])
  async function mutate(action: () => Promise<unknown>) {
    if (busy) return
    setBusy(true)
    setError(undefined)
    try {
      await action()
      await reload()
    } catch (cause) {
      reportCaughtError('app/src/features/local/folder-manager.tsx', cause)

      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }
  return (
    <Dialog open={opened} onOpenChange={setOpened}>
      <DialogTrigger render={<Button variant="outline" />}>
        <FolderCog aria-hidden="true" />
        管理文件
      </DialogTrigger>
      <DialogContent className="overflow-x-hidden">
        <DialogHeader>
          <DialogTitle>管理音乐文件</DialogTitle>
          <DialogDescription>
            {isAndroid()
              ? '添加音乐文件夹后自动扫描，回到前台时更新，也可手动重新扫描。'
              : '添加或移除本地音乐文件夹。已添加的文件夹会自动扫描，并同步文件变化。'}
          </DialogDescription>
        </DialogHeader>
        <div className="my-5 max-h-[40dvh] overflow-auto">
          {loading ? (
            <TextSkeleton />
          ) : folders.length ? (
            <ul className="flex flex-col gap-3">
              {folders.map((folder) => (
                <li
                  key={folder.path}
                  className="flex items-start gap-3 rounded-xl border border-border bg-muted/30 p-4"
                >
                  <Folder
                    className="mt-1 size-5 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <div className="min-w-0 flex-1">
                    <p className="break-all text-sm font-medium">{folder.name}</p>
                    <p className="mt-1 text-xs text-muted-foreground">
                      {folder.scanning ? '正在扫描…' : `${folder.tracks} 首音乐`}
                    </p>
                    {folder.error && <ErrorNotice error={folder.error} />}
                  </div>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={busy}
                    aria-label={`移除文件夹 ${folder.name}`}
                    title="移除目录索引，保留原始文件"
                    onClick={() =>
                      void mutate(() => nativeCall('remove_music_folder', { path: folder.path }))
                    }
                  >
                    <Trash2 className="text-destructive" aria-hidden="true" />
                  </Button>
                </li>
              ))}
            </ul>
          ) : (
            <div className="flex min-h-44 flex-col items-center justify-center gap-4 rounded-xl border-2 border-dashed border-border text-muted-foreground">
              <Folder className="size-12 opacity-50" aria-hidden="true" />
              <p className="text-sm">暂未添加文件夹</p>
            </div>
          )}
        </div>
        <div className="mb-4 min-w-0 overflow-hidden rounded-xl border border-border bg-muted/20 p-3.5">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <div className="min-w-0 flex-1">
              <p className="text-sm font-medium">重复歌曲检查</p>
              <p className="mt-0.5 text-xs text-muted-foreground">
                {checkingDuplicates
                  ? '正在检查本地曲库…'
                  : duplicates && duplicates.duplicateCount > 0
                    ? `发现 ${duplicates.groupCount} 组共 ${duplicates.duplicateCount} 首重复歌曲（可释放 ${formatMib(duplicates.removableBytes)}）${duplicates.skippedSaf > 0 ? `，另有 ${duplicates.skippedSaf} 首位于外部授权目录` : ''}`
                    : '未发现重复歌曲'}
              </p>
            </div>
            <Button
              variant="ghost"
              size="icon-sm"
              disabled={busy || checkingDuplicates || !isTauri()}
              aria-label="重新检查重复歌曲"
              title="重新检查"
              onClick={() => void checkDuplicates()}
            >
              <RefreshCw
                className={checkingDuplicates ? 'animate-spin' : undefined}
                aria-hidden="true"
              />
            </Button>
            {duplicates && duplicates.duplicateCount > duplicates.skippedSaf && (
              <Button
                variant="outline"
                size="sm"
                className="rounded-full"
                disabled={busy || checkingDuplicates || !isTauri()}
                onClick={() =>
                  void mutate(async () => {
                    const summary = await nativeCall<DedupeSummary>('dedupe_local_tracks')
                    setDedupeNotice(
                      summary.removed > 0
                        ? `已自动去重 ${summary.removed} 首重复歌曲，释放 ${formatMib(summary.freedBytes)}。`
                        : '没有可自动清理的重复歌曲。'
                    )
                    await checkDuplicates()
                  })
                }
              >
                <Sparkles aria-hidden="true" />
                自动去重
              </Button>
            )}
          </div>
          <AnimatePresence initial={false}>
            {dedupeNotice && (
              <motion.p
                key="dedupe-notice"
                className="mt-2 text-xs text-[var(--music-accent)]"
                initial={motionMode === 'off' ? false : { opacity: 0, y: 4 }}
                animate={{ opacity: 1, y: 0 }}
                exit={motionMode === 'off' ? undefined : { opacity: 0 }}
                transition={{ duration: motionMode === 'off' ? 0 : 0.18, ease: MOTION_EASE.push }}
              >
                {dedupeNotice}
              </motion.p>
            )}
          </AnimatePresence>
        </div>
        {error && <ErrorNotice error={error} />}
        <div className="flex flex-wrap gap-2">
          <Button
            variant="outline"
            className="flex-1 rounded-full"
            disabled={busy || !isTauri()}
            onClick={() =>
              void mutate(async () => {
                if (isAndroid()) {
                  await nativeCall('pick_music_folder')
                  return
                }
                const path = await open({
                  directory: true,
                  multiple: false,
                  title: '添加音乐文件夹'
                })
                if (typeof path === 'string') await nativeCall('add_music_folder', { path })
              })
            }
          >
            <Plus aria-hidden="true" />
            {busy ? '正在处理…' : '添加文件夹'}
          </Button>
          {onImport && (
            <Button
              variant="outline"
              className="flex-1 rounded-full"
              disabled={busy || importing || !isTauri()}
              onClick={onImport}
            >
              <Plus aria-hidden="true" />
              打开文件
            </Button>
          )}
          {folders.length > 0 && (
            <Button
              variant="ghost"
              disabled={busy || folders.some((f) => f.scanning)}
              onClick={() => void mutate(() => nativeCall('rescan_music_folders'))}
            >
              <RefreshCw aria-hidden="true" />
              重新扫描
            </Button>
          )}
        </div>
        <p className="mt-3 text-xs text-muted-foreground">
          移除文件夹只移除曲库索引，保留原始音乐文件。
        </p>
      </DialogContent>
    </Dialog>
  )
}
