import { Download } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { isDesktop } from '@/lib/platform'
import { cn } from '@/lib/utils'
import { useDownloads } from './download-provider'

export function DownloadProgressButton() {
  const downloads = useDownloads()
  const { page } = useMusicNavigation()
  if (!isDesktop()) return null
  const active = downloads.tasks.filter((task) =>
    ['waiting', 'running'].includes(task.state)
  ).length
  const selected = page.view === 'downloads'
  return (
    <Button
      variant="ghost"
      size="icon-sm"
      className={cn(selected && 'text-[var(--music-accent)] hover:text-[var(--music-accent)]')}
      aria-label={active ? `下载进度，${active} 个任务进行中` : '下载进度'}
      aria-current={selected ? 'page' : undefined}
      title={active ? `${active} 个下载任务进行中` : '下载进度'}
      onClick={() => {
        if (!selected) downloads.setOpen(true)
      }}
    >
      <Download aria-hidden="true" />
    </Button>
  )
}
