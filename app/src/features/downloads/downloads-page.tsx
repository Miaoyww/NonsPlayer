import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { DownloadManagerContent } from './download-dialog'

export function DownloadsPage() {
  return (
    <MusicPage aria-label="下载管理">
      <MusicPageHeader title="下载管理" />
      <p className="mb-6 text-sm text-muted-foreground">
        下载完成后自动写入标签，并加入本地音乐库；播放时优先加载本地文件。
      </p>
      <DownloadManagerContent embedded />
    </MusicPage>
  )
}
