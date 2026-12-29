import { useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { reportCaughtError } from '@/lib/diagnostics'
import { errorText } from '@/lib/player'
import { ErrorNotice } from '@/components/error-notice'
import { Switch } from '@/components/ui/switch'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/components/ui/select'
import { useLyricSources } from '@/features/lyrics/use-lyric-sources'
import { useLocalOptions } from '@/features/local/use-local-options'
import { SettingsCard } from '@/features/settings/shell/settings-card'
import { FolderManager } from '@/features/local/folder-manager'
import { ArtistSeparatorsDialog } from '@/features/local/artist-separators-dialog'
import { CoverRebuildSettings } from '@/features/local/cover-rebuild-settings'

export function LocalLibraryPage() {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string>()
  const [notice, setNotice] = useState<string>()
  const { showCovers, setShowCovers } = useLocalOptions()
  const { sources, ready, busy: sourceBusy, error: sourceError, setSources } = useLyricSources()
  const desktop = isTauri()

  async function perform(action: () => Promise<unknown>, message?: string) {
    if (busy) return
    setBusy(true)
    setError(undefined)
    setNotice(undefined)
    try {
      await action()
      if (message) setNotice(message)
    } catch (cause) {
      reportCaughtError('app/src/features/settings/pages/local-library.tsx', cause)
      setError(errorText(cause))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="flex flex-col gap-8">
      <div>
        <h2 className="text-xl font-bold">本地媒体库</h2>
        <p className="mt-2 text-sm text-muted-foreground">
          管理本地歌曲、封面、艺术家分隔符与音乐文件夹。
        </p>
      </div>
      <section aria-label="本地媒体库" className="flex flex-col gap-8">
        <SettingsCard
          searchId="local-lyrics-source"
          title="来源"
          description="本地歌曲可选择本地或在线歌词。所选来源无歌词时不换源；流媒体歌曲始终在线。"
        >
          <Select
            items={[
              { value: 'online', label: '在线' },
              { value: 'local', label: '本地' }
            ]}
            value={sources.localSource}
            disabled={!ready || sourceBusy || !desktop}
            onValueChange={(value) => {
              if (value === 'local' || value === 'online')
                void setSources({ ...sources, localSource: value })
            }}
          >
            <SelectTrigger className="w-40" aria-label="本地歌曲歌词来源">
              <SelectValue />
            </SelectTrigger>
            <SelectContent alignItemWithTrigger={false}>
              <SelectItem value="online">在线</SelectItem>
              <SelectItem value="local">本地</SelectItem>
            </SelectContent>
          </Select>
        </SettingsCard>
        {sourceError && <ErrorNotice error={sourceError} />}
        <SettingsCard
          searchId="local-covers"
          title="显示本地歌曲封面"
          description="显示内嵌封面，关闭可减少图片加载。"
        >
          <Switch
            aria-label="显示本地歌曲封面"
            checked={showCovers}
            disabled={busy || !desktop}
            onCheckedChange={(checked) => void perform(() => setShowCovers(checked))}
          />
        </SettingsCard>
        <SettingsCard
          searchId="artist-separators"
          title="艺术家分隔符"
          description="设置拆分艺术家名称的分隔符，保存后重新整理艺术家，不修改原始标签。"
        >
          <ArtistSeparatorsDialog
            disabled={busy || !desktop}
            onSaved={() => {
              setError(undefined)
              setNotice('艺术家分隔符已保存。')
            }}
          />
        </SettingsCard>
        <SettingsCard
          searchId="music-folders"
          title="音乐文件夹"
          description="管理音乐文件夹，自动扫描变更。"
        >
          <FolderManager />
        </SettingsCard>
        <CoverRebuildSettings />
      </section>
      {busy && (
        <p role="status" className="text-sm text-muted-foreground">
          正在更新…
        </p>
      )}
      {error && <ErrorNotice error={error} />}
      {notice && (
        <p role="status" className="text-sm text-muted-foreground">
          {notice}
        </p>
      )}
    </div>
  )
}
