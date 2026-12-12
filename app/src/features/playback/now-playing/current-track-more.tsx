import { Menu } from '@base-ui/react/menu'
import { ChevronRight, Copy, Download, Ellipsis, Info, Share2 } from 'lucide-react'
import { isTauri } from '@tauri-apps/api/core'
import { ActionButton } from '@/components/music/action-button'
import { songCopyName, useSongActions } from '@/components/music/song-actions'
import { useDownloads } from '@/features/downloads/download-provider'
import type { Track } from '@/lib/player'
import { isWindows } from '@/lib/platform'

export function CurrentTrackMore({ track }: { track?: Track }) {
  const actions = useSongActions()
  const downloads = useDownloads()
  const online = track?.source.kind === 'online'
  const available = !!track && online && isTauri()
  const link = track ? actions.songLink(track) : ''
  const title = !track
    ? '选择一首音乐后查看更多操作'
    : !isTauri()
      ? '仅桌面端支持更多操作'
      : !online
        ? '本地歌曲暂无可用的下载或分享操作'
        : '更多操作'
  return (
    <Menu.Root>
      <Menu.Trigger
        disabled={!available}
        render={<ActionButton variant="ghost" size="icon-sm" aria-label="更多操作" title={title} />}
      >
        <Ellipsis aria-hidden="true" />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Positioner className="z-[70]" side="bottom" align="end" sideOffset={6}>
          <Menu.Popup className="song-context-menu" aria-label="更多操作">
            {isWindows() && (
              <Menu.Item
                onClick={() =>
                  actions.run(
                    () => downloads.start(track!),
                    (result) => (typeof result === 'string' ? result.slice(0, 512) : undefined)
                  )
                }
              >
                <Download aria-hidden="true" />
                下载
              </Menu.Item>
            )}
            <Menu.SubmenuRoot>
              <Menu.SubmenuTrigger>
                <Share2 aria-hidden="true" />
                分享
                <ChevronRight className="ml-auto" aria-hidden="true" />
              </Menu.SubmenuTrigger>
              <Menu.Portal>
                <Menu.Positioner className="z-[71]" sideOffset={4}>
                  <Menu.Popup className="song-context-menu">
                    {link && (
                      <Menu.Item onClick={() => actions.copy(link)}>
                        <Copy aria-hidden="true" />
                        复制歌曲链接
                      </Menu.Item>
                    )}
                    <Menu.Item onClick={() => track && actions.copy(songCopyName(track))}>
                      <Copy aria-hidden="true" />
                      复制歌曲名称
                    </Menu.Item>
                    <Menu.Item onClick={() => track && actions.details(track)}>
                      <Info aria-hidden="true" />
                      更多信息
                    </Menu.Item>
                  </Menu.Popup>
                </Menu.Positioner>
              </Menu.Portal>
            </Menu.SubmenuRoot>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  )
}
