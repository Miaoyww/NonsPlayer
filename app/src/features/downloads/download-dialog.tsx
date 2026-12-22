import { AnimatePresence, motion } from 'motion/react'
import { MOTION_EASE, useMotionPolicy } from '@/motion'
import { errorText, nativeCall } from '@/lib/player'
import { reportCaughtError } from '@/lib/diagnostics'
import { TrackIdentity } from '@/components/music/track-identity'
import { Button } from '@/components/ui/button'
import { Progress } from '@/components/ui/progress'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import {
  Dialog,
  DialogDescription,
  DialogTitle
} from '@/components/animate-ui/components/base/dialog'
import {
  Dialog as ConfirmDialog,
  DialogContent as ConfirmDialogContent,
  DialogDescription as ConfirmDialogDescription,
  DialogHeader as ConfirmDialogHeader,
  DialogTitle as ConfirmDialogTitle
} from '@/components/ui/dialog'
import { WorkspaceDialogShell } from '@/components/workspace-dialog'
import {
  CheckCircle2,
  CircleAlert,
  FolderOpen,
  LoaderCircle,
  RotateCw,
  Trash2,
  X
} from 'lucide-react'
import { cn } from 'cn'
import { useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { isAndroid } from '@/lib/platform'
import { useDownloads, type DownloadState, type DownloadTask } from './download-provider'

const labels: Record<DownloadState, string> = {
  waiting: '等待下载',
  running: '下载中',
  completed: '已完成',
  failed: '下载失败',
  cancelled: '已取消'
}

const qualityLabels: Record<string, string> = {
  standard: '标准',
  higher: '较高',
  exhigh: '极高',
  lossless: '无损',
  hires: 'Hi-Res'
}

function bytesText(bytes: number) {
  return `${(bytes / 1048576).toFixed(1)} MiB`
}

function percent(task: DownloadTask) {
  if (task.state === 'completed') return 100
  if (!task.total) return null
  return Math.min(100, Math.floor((task.bytes / task.total) * 100))
}

function sorted(tasks: DownloadTask[]) {
  const rank: Record<DownloadState, number> = {
    running: 0,
    waiting: 1,
    failed: 2,
    cancelled: 3,
    completed: 4
  }
  return [...tasks].sort((a, b) => rank[a.state] - rank[b.state] || b.id - a.id)
}

function TaskList({
  tasks,
  empty,
  busy,
  run,
  onRequestDeleteFile
}: {
  tasks: DownloadTask[]
  empty: string
  busy: boolean
  run: (key: number | string, action: () => Promise<unknown>) => void
  onRequestDeleteFile: (task: DownloadTask) => void
}) {
  const mobile = isAndroid()
  const { mode: motionMode } = useMotionPolicy()
  if (!tasks.length) {
    return <p className="py-12 text-center text-sm text-muted-foreground">{empty}</p>
  }
  const renderTask = (task: DownloadTask) => {
    const progressNode =
      task.state === 'running' || task.state === 'waiting' ? (
        <div className={cn('flex min-w-0 flex-col gap-1.5', !mobile && 'w-44 shrink-0')}>
          <Progress value={percent(task)} aria-label={`${task.track.title} 下载进度`} />
          <p className="flex justify-between text-xs tabular-nums text-muted-foreground">
            <span>
              {bytesText(task.bytes)}
              {task.total ? ` / ${bytesText(task.total)}` : ''}
            </span>
            <span>
              {task.actualQuality
                ? (qualityLabels[task.actualQuality] ?? task.actualQuality)
                : (qualityLabels[task.quality] ?? task.quality)}
            </span>
          </p>
        </div>
      ) : null
    const statusIcon =
      task.state === 'running' || task.state === 'waiting' ? (
        <LoaderCircle className="size-3.5 shrink-0 motion-safe:animate-spin" aria-hidden />
      ) : task.state === 'completed' ? (
        <CheckCircle2 className="size-3.5 shrink-0 text-[var(--music-accent)]" aria-hidden />
      ) : (
        <CircleAlert className="size-3.5 shrink-0 text-destructive" aria-hidden />
      )
    const actionsNode = (
      <div className="flex shrink-0 items-center gap-0.5">
        {task.state === 'completed' && !mobile && (
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={busy}
            aria-label={`在文件夹中显示 ${task.track.title}`}
            title="在文件夹中显示"
            onClick={() => void run(task.id, () => downloadsReveal(task.id))}
          >
            <FolderOpen aria-hidden="true" />
          </Button>
        )}
        {(task.state === 'running' || task.state === 'waiting') && (
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={busy}
            aria-label={`取消下载 ${task.track.title}`}
            title="取消下载"
            onClick={() => void run(task.id, () => downloadsCancel(task.id))}
          >
            <X aria-hidden="true" />
          </Button>
        )}
        {(task.state === 'failed' || task.state === 'cancelled') && (
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={busy}
            aria-label={`重试下载 ${task.track.title}`}
            title="重试下载"
            onClick={() => void run(task.id, () => downloadsRetry(task.id))}
          >
            <RotateCw aria-hidden="true" />
          </Button>
        )}
        {task.state === 'completed' && (
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={busy}
            aria-label={`删除本地文件 ${task.track.title}`}
            title="删除本地文件并移除记录"
            onClick={() => onRequestDeleteFile(task)}
          >
            <Trash2 className="text-destructive" aria-hidden="true" />
          </Button>
        )}
        {['completed', 'failed', 'cancelled'].includes(task.state) && (
          <Button
            variant="ghost"
            size="icon-sm"
            disabled={busy}
            aria-label={`移除下载记录 ${task.track.title}`}
            title="移除记录"
            onClick={() => void run(task.id, () => downloadsRemove(task.id))}
          >
            {task.state === 'completed' ? <X aria-hidden="true" /> : <Trash2 aria-hidden="true" />}
          </Button>
        )}
      </div>
    )
    const cardClass = cn(
      'download-task-card w-full overflow-hidden rounded-2xl border border-border/70 bg-muted/20',
      task.state === 'completed' ? 'p-3' : 'p-3.5'
    )
    if (!mobile) {
      return (
        <article key={task.id} className={cardClass}>
          <div className="flex min-w-0 items-center gap-3">
            <div className="min-w-0 flex-1 overflow-hidden">
              <TrackIdentity track={task.track} />
            </div>
            {progressNode}
            <div className="ml-auto flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
              {statusIcon}
              <span>{labels[task.state]}</span>
            </div>
            {actionsNode}
          </div>
          {task.error && <p className="mt-2 break-all text-xs text-destructive">{task.error}</p>}
          {task.warning && (
            <p className="mt-1 break-all text-xs text-amber-600 dark:text-amber-400">
              {task.warning}
            </p>
          )}
        </article>
      )
    }
    return (
      <motion.article
        key={task.id}
        layout={motionMode !== 'off' ? 'position' : false}
        initial={motionMode === 'off' ? false : { opacity: 0, y: 8 }}
        animate={{ opacity: 1, y: 0 }}
        exit={motionMode === 'off' ? undefined : { opacity: 0, x: -24 }}
        transition={{ duration: motionMode === 'off' ? 0 : 0.18, ease: MOTION_EASE.push }}
        className={cardClass}
      >
        <div className="flex w-full min-w-0 flex-col gap-2">
          <div className="flex w-full min-w-0 items-center gap-2">
            <div className="min-w-0 flex-1 overflow-hidden">
              <TrackIdentity track={task.track} />
            </div>
            {actionsNode}
          </div>
          {progressNode}
        </div>
        <div className="mt-3 flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
          {statusIcon}
          <span>{labels[task.state]}</span>
          {task.error && <span className="break-all text-destructive">· {task.error}</span>}
        </div>
        {task.warning && (
          <p className="mt-1 break-all text-xs text-amber-600 dark:text-amber-400">
            {task.warning}
          </p>
        )}
      </motion.article>
    )
  }
  return (
    <div className="flex flex-col gap-2">
      {mobile ? (
        <AnimatePresence initial={false}>{tasks.map(renderTask)}</AnimatePresence>
      ) : (
        tasks.map(renderTask)
      )}
    </div>
  )
}

const downloadsReveal = (id: number) => nativeCall('downloads_reveal', { id })
const downloadsCancel = (id: number) => nativeCall('downloads_cancel', { id })
const downloadsRetry = (id: number) => nativeCall('downloads_retry', { id })
const downloadsRemove = (id: number, deleteFile = false) =>
  nativeCall('downloads_remove', { id, deleteFile })

export function DownloadManagerContent({ embedded = false }: { embedded?: boolean }) {
  const downloads = useDownloads()
  const [busy, setBusy] = useState<number | string>()
  const [error, setError] = useState<string>()
  const [directory, setDirectory] = useState<string>()
  const [confirmDeleteTask, setConfirmDeleteTask] = useState<DownloadTask>()
  const tasks = sorted(downloads.tasks)
  const activeTasks = tasks.filter((task) => task.state !== 'completed')
  const completedTasks = tasks.filter((task) => task.state === 'completed')
  const finished = tasks.some((task) => ['completed', 'failed', 'cancelled'].includes(task.state))
  const cancellable = tasks.filter((task) => task.state === 'running' || task.state === 'waiting')
  const retryable = tasks.filter((task) => task.state === 'failed' || task.state === 'cancelled')

  useEffect(() => {
    if ((!embedded && !downloads.open) || !isTauri()) return
    let disposed = false
    void nativeCall<{ directory: string }>('download_settings')
      .then((settings) => {
        if (!disposed) setDirectory(settings.directory)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/downloads/download-dialog.tsx', cause)
        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
    }
  }, [downloads.open, embedded])

  async function run(key: number | string, action: () => Promise<unknown>) {
    if (busy !== undefined) return
    setBusy(key)
    setError(undefined)
    try {
      await action()
    } catch (cause) {
      reportCaughtError('app/src/features/downloads/download-dialog.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(undefined)
    }
  }
  return (
    <div
      className={cn(
        'flex min-h-0 w-full flex-col',
        embedded ? 'gap-4' : 'h-full overflow-hidden p-4 sm:p-10'
      )}
    >
      {!embedded && (
        <header className="shrink-0 pr-10">
          <DialogTitle className="text-xl font-bold">下载管理</DialogTitle>
          <DialogDescription className="mt-2">
            {isAndroid()
              ? '下载完成后自动写入标签，并加入本地音乐库；播放时优先加载本地文件，可在“设置 / 下载管理”中重新打开。'
              : '下载完成后自动写入标签，并加入本地音乐库；关闭弹窗后下载继续，可从标题栏重新打开。'}
          </DialogDescription>
        </header>
      )}
      {error && <p className="shrink-0 text-sm text-destructive">{error}</p>}
      <Tabs defaultValue="active" className={cn('min-h-0 flex-1 gap-3', !embedded && 'mt-5')}>
        <div className="flex min-w-0 flex-col gap-2 sm:flex-row sm:items-center sm:gap-4">
          <TabsList aria-label="下载分类">
            <TabsTrigger value="active">
              下载中
              <span className="text-xs tabular-nums text-muted-foreground">
                {activeTasks.length}
              </span>
            </TabsTrigger>
            <TabsTrigger value="completed">
              已下载
              <span className="text-xs tabular-nums text-muted-foreground">
                {completedTasks.length}
              </span>
            </TabsTrigger>
          </TabsList>
          <div className="flex min-w-0 items-center gap-1.5 sm:ml-auto sm:justify-end">
            <span
              className="min-w-0 flex-1 truncate text-xs text-muted-foreground sm:max-w-96 sm:flex-none"
              title={directory}
            >
              当前下载位置：{directory ?? '正在读取…'}
            </span>
            {!isAndroid() && (
              <Button
                variant="ghost"
                size="icon-sm"
                disabled={busy !== undefined || !isTauri()}
                aria-label="打开下载目录"
                title="打开下载目录"
                onClick={() => void run('directory', () => nativeCall('open_download_directory'))}
              >
                <FolderOpen aria-hidden="true" />
              </Button>
            )}
          </div>
        </div>
        <TabsContent value="active" className={cn('min-h-0 pr-1', !embedded && 'overflow-auto')}>
          <TaskList
            tasks={activeTasks}
            empty={
              isAndroid()
                ? '暂无下载任务，在歌曲菜单或批量操作中选择“下载”即可开始。'
                : '暂无下载任务，右键在线歌曲选择“下载”即可开始。'
            }
            busy={busy !== undefined}
            run={run}
            onRequestDeleteFile={setConfirmDeleteTask}
          />
        </TabsContent>
        <TabsContent value="completed" className={cn('min-h-0 pr-1', !embedded && 'overflow-auto')}>
          <TaskList
            tasks={completedTasks}
            empty="还没有已下载的歌曲。"
            busy={busy !== undefined}
            run={run}
            onRequestDeleteFile={setConfirmDeleteTask}
          />
        </TabsContent>
      </Tabs>
      {(cancellable.length > 0 || retryable.length > 0 || finished || !embedded) && (
        <div className="mt-2 flex shrink-0 flex-wrap justify-end gap-2">
          {cancellable.length > 0 && (
            <Button
              variant="outline"
              disabled={busy !== undefined}
              onClick={() =>
                void run('cancel-all', async () => {
                  for (const task of cancellable) {
                    await downloadsCancel(task.id)
                  }
                })
              }
            >
              <X className="size-4" aria-hidden="true" />
              全部取消（{cancellable.length}）
            </Button>
          )}
          {retryable.length > 0 && (
            <Button
              variant="outline"
              disabled={busy !== undefined}
              onClick={() =>
                void run('retry-all', async () => {
                  for (const task of retryable) {
                    await downloadsRetry(task.id)
                  }
                })
              }
            >
              <RotateCw className="size-4" aria-hidden="true" />
              全部重试（{retryable.length}）
            </Button>
          )}
          {finished && (
            <Button
              variant="outline"
              disabled={busy !== undefined}
              onClick={() => void run('clear', () => downloads.clearFinished())}
            >
              清除已结束
            </Button>
          )}
          {!embedded && (
            <Button variant="outline" onClick={() => downloads.setOpen(false)}>
              关闭
            </Button>
          )}
        </div>
      )}
      <ConfirmDialog
        open={!!confirmDeleteTask}
        onOpenChange={(open) => {
          if (!open && busy === undefined) setConfirmDeleteTask(undefined)
        }}
      >
        <ConfirmDialogContent>
          <ConfirmDialogHeader>
            <ConfirmDialogTitle>删除本地文件</ConfirmDialogTitle>
            <ConfirmDialogDescription>
              确定要删除「{confirmDeleteTask?.track.title}
              」吗？将永久删除本地音频文件并移除该条下载记录，此操作无法撤销。
            </ConfirmDialogDescription>
          </ConfirmDialogHeader>
          <div className="flex justify-end gap-2">
            <Button
              variant="outline"
              disabled={busy !== undefined}
              onClick={() => setConfirmDeleteTask(undefined)}
            >
              取消
            </Button>
            <Button
              variant="destructive"
              disabled={busy !== undefined || !confirmDeleteTask}
              onClick={() => {
                if (!confirmDeleteTask) return
                const target = confirmDeleteTask
                void run(target.id, async () => {
                  await downloadsRemove(target.id, true)
                  setConfirmDeleteTask(undefined)
                })
              }}
            >
              确认删除
            </Button>
          </div>
        </ConfirmDialogContent>
      </ConfirmDialog>
    </div>
  )
}

export function DownloadDialog() {
  const downloads = useDownloads()
  if (isAndroid()) return null
  return (
    <Dialog open={downloads.open} onOpenChange={(open) => downloads.setOpen(open)}>
      <WorkspaceDialogShell title="下载管理">
        <DownloadManagerContent />
      </WorkspaceDialogShell>
    </Dialog>
  )
}
