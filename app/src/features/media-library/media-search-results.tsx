import { useState } from 'react'
import { Search, X } from 'lucide-react'
import {
  Tabs as MusicTabs,
  TabsList,
  TabsTab,
  TabsPanel
} from '@/components/animate-ui/components/base/tabs'
import { Input } from '@/components/ui/input'
import { ActionButton } from '@/components/music/action-button'
import { LOCAL_TABS, MediaResults, useMediaResults, type MediaResultProps } from './media-results'

export function MediaSearchResults({
  provider,
  keyword,
  refresh,
  onError,
  onNotice
}: Omit<MediaResultProps, 'kind' | 'list'>) {
  const [resultKind, setResultKind] = useState('all')
  const song = useMediaResults(provider, 'song', keyword, refresh)
  const artist = useMediaResults(provider, 'artist', keyword, refresh)
  const album = useMediaResults(provider, 'album', keyword, refresh)
  const lists = { song, artist, album }
  const empty = Object.values(lists).every(
    (list) => list.metadata && !list.busy && !list.error && !list.more && !list.items.length
  )
  if (empty) {
    return (
      <div className="search-empty" role="status">
        <Search aria-hidden="true" />
        <p>没有找到与“{keyword}”匹配的音乐、艺术家或专辑</p>
        <span>
          {provider.kind === 'local'
            ? '试试其他关键词，或添加音乐文件和文件夹。'
            : '试试其他关键词。'}
        </span>
      </div>
    )
  }
  return (
    <MusicTabs
      orientation="vertical"
      value={resultKind}
      onValueChange={setResultKind}
      className="local-search-results"
    >
      <TabsList className="music-tabs local-search-nav" aria-label="媒体库搜索结果类型">
        {[{ value: 'all', label: '所有', icon: Search }, ...LOCAL_TABS.slice(0, 3)].map(
          ({ value, label, icon: Icon }) => (
            <TabsTab key={value} value={value}>
              <Icon aria-hidden="true" />
              {label}
            </TabsTab>
          )
        )}
      </TabsList>
      <div className="min-w-0 flex-1">
        <TabsPanel value="all" transition={{ duration: 0.15 }}>
          {LOCAL_TABS.slice(0, 3).map(({ value, label }) => (
            <MediaResults
              key={value}
              provider={provider}
              sectionTitle={label}
              kind={value}
              keyword={keyword}
              refresh={refresh}
              list={lists[value as keyof typeof lists]}
              onError={onError}
              onNotice={onNotice}
            />
          ))}
        </TabsPanel>
        {LOCAL_TABS.slice(0, 3).map(({ value }) => (
          <TabsPanel key={value} value={value} transition={{ duration: 0.15 }}>
            <MediaResults
              key={value}
              provider={provider}
              kind={value}
              keyword={keyword}
              refresh={refresh}
              list={lists[value as keyof typeof lists]}
              onError={onError}
              onNotice={onNotice}
            />
          </TabsPanel>
        ))}
      </div>
    </MusicTabs>
  )
}

export interface SearchFormProps {
  mobile: boolean
  value: string
  hasQuery: boolean
  onChange: (value: string) => void
  onSubmit: () => void
  onClear: () => void
}

export function MediaSearchForm({
  mobile,
  value,
  hasQuery,
  onChange,
  onSubmit,
  onClear
}: SearchFormProps) {
  return (
    <form
      className="local-search"
      onSubmit={(event) => {
        event.preventDefault()
        onSubmit()
      }}
    >
      {mobile && <Search className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />}
      <Input
        type={mobile ? 'search' : undefined}
        inputMode={mobile ? 'search' : undefined}
        enterKeyHint={mobile ? 'search' : undefined}
        aria-label="搜索媒体库、艺术家或专辑"
        placeholder={mobile ? '搜索媒体库' : '搜索音乐、艺术家、专辑'}
        value={value}
        maxLength={100}
        onChange={(event) => onChange(event.target.value)}
        className={mobile ? 'local-search-input min-w-0 flex-1' : undefined}
      />
      {(mobile ? value || hasQuery : hasQuery) && (
        <ActionButton
          type="button"
          variant="ghost"
          size="icon-sm"
          className="shrink-0 rounded-full"
          aria-label="清除媒体库搜索"
          onClick={onClear}
        >
          <X aria-hidden="true" />
        </ActionButton>
      )}
      <button type="submit" className="sr-only">
        搜索
      </button>
    </form>
  )
}
