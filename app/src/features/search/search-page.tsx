import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from 'react'
import { Popover } from '@base-ui/react/popover'
import { isTauri } from '@tauri-apps/api/core'
import {
  AlertCircle,
  ChevronDown,
  Disc3,
  ListMusic,
  Mic2,
  Music2,
  RefreshCw,
  Search
} from 'lucide-react'
import { Tabs, TabsList, TabsTab } from '@/components/animate-ui/components/base/tabs'
import { errorText, nativeCall, usePlayer, type Track } from '@/lib/player'
import { playLibraryCollection } from '@/features/library/shared/library-api'
import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'
import { TrackList } from '@/components/music/track-list'
import { TrackListSkeleton, CollectionGridSkeleton } from '@/components/music/loading'
import { PlaylistCard } from '@/features/library/playlist/playlist-card'
import { AlbumCard } from '@/features/library/album/album-card'
import { InfiniteLoad } from '@/components/music/infinite-load'
import { ActionButton } from '@/components/music/action-button'
import { musicClient } from '@/features/music/client'
import { musicCollection } from '@/features/music/entities'
import { useMusicSources } from '@/features/music/use-music-sources'
import { searchSources } from '@/features/music/source-preferences'
import { AggregateQuery, type SearchSource, type SourceProgress } from './aggregate-query'
import { MusicSearch } from './music-search'
import { isAndroid } from '@/lib/platform'
import { cn } from '@/lib/utils'
import { TrackAggregation } from './track-aggregation'
import { AggregateTrackResults } from './aggregate-track-results'
import { trackSource } from '@/features/music/source-label'
import {
  useResourceProviders,
  providerSearchSources,
  searchResourceProvider
} from '@/features/music/resource-providers'

const categories = [
  { value: 'track', label: '单曲', icon: Music2 },
  { value: 'playlist', label: '歌单', icon: ListMusic },
  { value: 'artist', label: '歌手', icon: Mic2 },
  { value: 'album', label: '专辑', icon: Disc3 }
] as const
type SearchKind = (typeof categories)[number]['value']
type Result = Track | MusicCollection

interface ProviderGroup {
  provider: string
  name: string
  items: SourceProgress[]
}

function sourceStatusText(value: SourceProgress): string | undefined {
  return (
    value.unavailable ??
    (value.busy ? '搜索中…' : value.error ? '失败' : value.capped ? '已达上限' : undefined)
  )
}

function sourceTitle(value: SourceProgress): string {
  return (
    value.unavailable ?? value.error ?? (value.capped ? '已达本次上限' : '数量仅统计已加载结果')
  )
}

function ProviderGroupChip({
  group,
  activeFilter,
  onSelect,
  onRetry
}: {
  group: ProviderGroup
  activeFilter: string
  onSelect: (source: string) => void
  onRetry: (source: string) => void
}) {
  const [open, setOpen] = useState(false)
  const selected = group.items.find((item) => item.source === activeFilter)
  const totalCount = group.items.reduce((sum, item) => sum + item.count, 0)
  const anyBusy = group.items.some((item) => item.busy)
  const errorCount = group.items.filter((item) => item.error).length
  const label = selected ? `${group.name} · ${selected.platformName ?? selected.name}` : group.name
  const count = selected ? selected.count : totalCount

  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        render={
          <ActionButton
            size="sm"
            variant="outline"
            className={cn(
              'h-8 gap-1.5 rounded-full border-border/80 px-3 text-xs aria-pressed:border-primary aria-pressed:bg-primary/10 aria-pressed:text-primary aria-pressed:ring-1 aria-pressed:ring-primary',
              !selected && totalCount === 0 && !anyBusy && !errorCount && 'opacity-65'
            )}
            aria-pressed={Boolean(selected)}
            title={
              selected
                ? sourceTitle(selected)
                : `${group.name}：${group.items.length} 个来源，已加载 ${totalCount} 条`
            }
          />
        }
      >
        <span className="max-w-44 truncate">{label}</span>
        <span className="rounded-full bg-muted px-1.5 py-0.5 text-[11px] leading-none tabular-nums text-muted-foreground">
          {count}
        </span>
        {errorCount > 0 && (
          <AlertCircle
            className="size-3.5 shrink-0 text-destructive"
            aria-label={`${errorCount} 个来源请求失败`}
          />
        )}
        {anyBusy && !errorCount && <span className="text-[11px] text-muted-foreground">…</span>}
        <ChevronDown className="size-3 shrink-0 text-muted-foreground" aria-hidden="true" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner side="bottom" align="start" sideOffset={6} className="z-50">
          <Popover.Popup className="min-w-60 rounded-xl border border-border bg-popover p-1.5 text-popover-foreground shadow-lg outline-none">
            <p className="px-2.5 py-1 text-[11px] font-medium text-muted-foreground">
              {group.name}（{group.items.length} 个平台）
            </p>
            <div className="flex flex-col gap-0.5">
              {group.items.map((item) => {
                const active = activeFilter === item.source
                const status = sourceStatusText(item)
                return (
                  <div key={item.source} className="flex items-center gap-1">
                    <button
                      type="button"
                      className={cn(
                        'flex min-h-8 min-w-0 flex-1 cursor-pointer items-center justify-between gap-2 rounded-lg px-2.5 text-left text-xs transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring',
                        active && 'bg-primary/10 font-medium text-primary',
                        !active &&
                          item.count === 0 &&
                          !item.busy &&
                          !item.error &&
                          'text-muted-foreground'
                      )}
                      aria-pressed={active}
                      title={sourceTitle(item)}
                      onClick={() => {
                        onSelect(item.source)
                        setOpen(false)
                      }}
                    >
                      <span className="truncate">{item.platformName ?? item.name}</span>
                      <span className="flex shrink-0 items-center gap-1.5">
                        {status && (
                          <span
                            className={cn(
                              'text-[11px]',
                              item.error ? 'text-destructive' : 'text-muted-foreground'
                            )}
                          >
                            {status}
                          </span>
                        )}
                        <span className="rounded-full bg-muted px-1.5 py-0.5 text-[11px] leading-none tabular-nums text-muted-foreground">
                          {item.count}
                        </span>
                      </span>
                    </button>
                    {item.error && (
                      <ActionButton
                        size="icon-sm"
                        variant="ghost"
                        aria-label={`重试 ${item.name}`}
                        title="重试"
                        onClick={() => onRetry(item.source)}
                      >
                        <RefreshCw className="size-3.5" aria-hidden="true" />
                      </ActionButton>
                    )}
                  </div>
                )
              })}
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}

function ZeroResultsChip({
  items,
  onSelect
}: {
  items: SourceProgress[]
  onSelect: (source: string) => void
}) {
  const [open, setOpen] = useState(false)
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger
        render={
          <ActionButton
            size="sm"
            variant="ghost"
            className="h-8 gap-1 rounded-full px-2.5 text-xs text-muted-foreground hover:text-foreground"
            title={items.map((item) => item.name).join('、')}
          />
        }
      >
        无结果
        <span className="rounded-full bg-muted px-1.5 py-0.5 text-[11px] leading-none tabular-nums">
          {items.length}
        </span>
        <ChevronDown className="size-3 shrink-0" aria-hidden="true" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner side="bottom" align="start" sideOffset={6} className="z-50">
          <Popover.Popup className="min-w-44 rounded-xl border border-border bg-popover p-1.5 text-popover-foreground shadow-lg outline-none">
            <div className="flex flex-col gap-0.5">
              {items.map((item) => (
                <button
                  key={item.source}
                  type="button"
                  className="flex min-h-8 w-full cursor-pointer items-center justify-between gap-2 rounded-lg px-2.5 text-left text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
                  onClick={() => {
                    onSelect(item.source)
                    setOpen(false)
                  }}
                >
                  <span className="truncate">{item.name}</span>
                  <span className="tabular-nums">0</span>
                </button>
              ))}
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  )
}

function Results({
  kind,
  keyword,
  sources,
  filter: controlledFilter,
  onFilterChange,
  onSummaryChange,
  onError,
  onNotice
}: {
  kind: SearchKind
  keyword: string
  sources: SearchSource[]
  filter?: string
  onFilterChange?: (filter: string) => void
  onSummaryChange?: (summary: string) => void
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}) {
  const { navigate } = useMusicNavigation()
  const player = usePlayer('index', 'queue')
  const [localFilter, setLocalFilter] = useState('all')
  const rawFilter = controlledFilter ?? localFilter
  const setFilter = useCallback(
    (next: string) => {
      if (onFilterChange) onFilterChange(next)
      else setLocalFilter(next)
    },
    [onFilterChange]
  )
  const [playing, setPlaying] = useState(false)
  const { query, aggregation } = useMemo(() => {
    const aggregation = new TrackAggregation(sources.map((value) => value.source))
    const query = new AggregateQuery<Result>(
      sources,
      async (source, cursor) => {
        const provider = sources.find((value) => value.source === source)
        if (provider?.provider) return searchResourceProvider(provider, keyword, cursor)
        const response = await musicClient.query(source, {
          operation: 'search',
          keyword,
          kind,
          page: { cursor, limit: kind === 'track' ? 50 : 30 }
        })
        if (kind === 'track' && response.type === 'tracks')
          return {
            items: await musicClient.queueTracks(source, response.data.items),
            nextCursor: response.data.nextCursor
          }
        if (kind !== 'track' && response.type === 'entities')
          return {
            items: response.data.items.map(musicCollection),
            nextCursor: response.data.nextCursor
          }
        throw new Error('音乐来源返回了错误的搜索结果')
      },
      (item) => ('key' in item ? item.key : JSON.stringify(item.reference)),
      errorText,
      1000,
      kind === 'track'
        ? (batch) =>
            aggregation.append(
              batch.map(({ item }) => ({ source: trackSource(item as Track), item: item as Track }))
            )
        : undefined
    )
    return { query, aggregation }
  }, [sources, keyword, kind])
  const state = useSyncExternalStore(query.subscribe, query.getSnapshot)
  useEffect(() => {
    query.start()
    if (isTauri() && keyword) query.loadVisible('all')
    return () => query.dispose()
  }, [query, keyword])
  const filter =
    rawFilter === 'all' || state.sources.some((value) => value.source === rawFilter)
      ? rawFilter
      : 'all'
  const visibleSources = state.sources.filter(
    (value) => filter === 'all' || filter === value.source
  )
  const items = state.items
    .filter((value) => filter === 'all' || value.source === filter)
    .map((value) => value.item)
  const busy = visibleSources.some((value) => value.busy)
  const more = visibleSources.some((value) => value.more && !value.error)
  const tracks = items as Track[]
  const aggregatedCount = aggregation.getSnapshot().length
  const summaryText =
    kind === 'track' && filter === 'all'
      ? state.items.length > aggregatedCount
        ? `已聚合 ${aggregatedCount} 首 · 去重自 ${state.items.length} 条已加载结果`
        : `已聚合 ${aggregatedCount} 首歌曲 · 来源数量仅统计已加载结果`
      : '来源推荐顺序'

  useEffect(() => {
    onSummaryChange?.(summaryText)
  }, [onSummaryChange, summaryText])

  const { primaryChips, providerGroups, zeroIdleChips } = useMemo(() => {
    const providerBuckets = new Map<string, SourceProgress[]>()
    for (const item of state.sources) {
      if (!item.provider) continue
      const bucket = providerBuckets.get(item.provider) ?? []
      bucket.push(item)
      providerBuckets.set(item.provider, bucket)
    }
    const groupedProviders = new Set<string>()
    const groups: ProviderGroup[] = []
    for (const [provider, bucket] of providerBuckets) {
      if (bucket.length < 2) continue
      groupedProviders.add(provider)
      groups.push({
        provider,
        name: bucket[0].providerName ?? provider,
        items: bucket
      })
    }
    const standalone = state.sources.filter(
      (item) => !item.provider || !groupedProviders.has(item.provider)
    )
    const hasAnyResult = state.sources.some((item) => item.count > 0)
    const idleZeros = hasAnyResult
      ? standalone.filter(
          (item) =>
            !item.busy &&
            !item.error &&
            !item.unavailable &&
            item.count === 0 &&
            filter !== item.source
        )
      : []
    const tuckZeros = idleZeros.length >= 2
    const tuckedSet = new Set(tuckZeros ? idleZeros.map((item) => item.source) : [])
    return {
      primaryChips: standalone.filter((item) => !tuckedSet.has(item.source)),
      providerGroups: groups,
      zeroIdleChips: tuckZeros ? idleZeros : []
    }
  }, [state.sources, filter])

  const failedVisibleSources = visibleSources.filter((value) => value.error)
  const retrySource = (source: string) => void query.load(source, true)

  async function playCollection(item: MusicCollection) {
    if (playing) return
    setPlaying(true)
    try {
      if (await playLibraryCollection(item)) onNotice('已将前 1000 首歌曲加入播放队列。')
    } catch (cause) {
      reportCaughtError('app/src/features/search/search-page.tsx', cause)

      onError(cause)
    } finally {
      setPlaying(false)
    }
  }
  const open = (item: MusicCollection) => navigate('collection', '', item)
  return (
    <>
      <div
        className="mb-2.5 flex flex-wrap items-center gap-1.5"
        role="group"
        aria-label="搜索来源筛选"
      >
        <ActionButton
          size="sm"
          variant="outline"
          className="h-8 gap-1.5 rounded-full border-border/80 px-3 text-xs aria-pressed:border-primary aria-pressed:bg-primary/10 aria-pressed:text-primary aria-pressed:ring-1 aria-pressed:ring-primary"
          aria-pressed={filter === 'all'}
          title="数量仅统计已加载结果"
          onClick={() => setFilter('all')}
        >
          聚合
          <span className="rounded-full bg-muted px-1.5 py-0.5 text-[11px] leading-none tabular-nums text-muted-foreground">
            {kind === 'track' ? aggregatedCount : state.items.length}
          </span>
          {state.sources.some((value) => value.busy) && (
            <span className="text-[11px] text-muted-foreground">搜索中…</span>
          )}
        </ActionButton>
        {primaryChips.map((value) => {
          const status = sourceStatusText(value)
          const muted =
            filter !== value.source &&
            value.count === 0 &&
            !value.busy &&
            !value.error &&
            !value.unavailable
          return (
            <ActionButton
              key={value.source}
              size="sm"
              variant="outline"
              className={cn(
                'h-8 gap-1.5 rounded-full border-border/80 px-3 text-xs aria-pressed:border-primary aria-pressed:bg-primary/10 aria-pressed:text-primary aria-pressed:ring-1 aria-pressed:ring-primary',
                value.error &&
                  'border-destructive/40 text-destructive hover:bg-destructive/5 aria-pressed:border-destructive aria-pressed:text-destructive',
                muted && 'opacity-65'
              )}
              aria-pressed={filter === value.source}
              title={sourceTitle(value)}
              onClick={() => setFilter(value.source)}
            >
              {value.name}
              <span className="rounded-full bg-muted px-1.5 py-0.5 text-[11px] leading-none tabular-nums text-muted-foreground">
                {value.count}
              </span>
              {status && (
                <span
                  className={cn(
                    'text-[11px]',
                    value.error ? 'text-destructive' : 'text-muted-foreground'
                  )}
                >
                  {status}
                </span>
              )}
            </ActionButton>
          )
        })}
        {providerGroups.map((group) => (
          <ProviderGroupChip
            key={group.provider}
            group={group}
            activeFilter={filter}
            onSelect={setFilter}
            onRetry={retrySource}
          />
        ))}
        {zeroIdleChips.length > 0 && <ZeroResultsChip items={zeroIdleChips} onSelect={setFilter} />}
      </div>
      {failedVisibleSources.length > 0 && (
        <div className="mb-2 flex flex-wrap items-center gap-x-4 gap-y-1 text-xs">
          {failedVisibleSources.map((value) => (
            <div key={value.source} className="flex items-center gap-1.5">
              <ErrorNotice error={`${value.name}：${value.error}`} />
              <ActionButton
                size="sm"
                variant="ghost"
                className="h-7 gap-1 px-2 text-xs"
                onClick={() => retrySource(value.source)}
              >
                <RefreshCw className="size-3" aria-hidden="true" />
                重试
              </ActionButton>
            </div>
          ))}
        </div>
      )}
      {!onSummaryChange && <p className="mb-2 text-xs text-muted-foreground">{summaryText}</p>}
      {busy && !items.length ? (
        kind === 'track' ? (
          <TrackListSkeleton sortable={false} />
        ) : (
          <CollectionGridSkeleton artist={kind === 'artist'} />
        )
      ) : items.length ? (
        kind === 'track' ? (
          filter === 'all' ? (
            <AggregateTrackResults
              groups={aggregation.getSnapshot()}
              hasMore={more}
              currentKey={player.index === null ? undefined : player.queue[player.index]?.key}
              onError={onError}
              onNotice={onNotice}
            />
          ) : (
            <TrackList
              tracks={tracks}
              hasMore={more}
              busy={false}
              sortable={!isAndroid()}
              currentKey={player.index === null ? undefined : player.queue[player.index]?.key}
              onPlay={(index, values) => {
                const start = Math.max(0, index - 999)
                void nativeCall('play_queue', {
                  keys: values.slice(start, start + 1000).map((track) => track.key),
                  index: index - start,
                  origin: { kind: 'search' }
                }).catch(onError)
              }}
              onAppend={(track) =>
                void nativeCall('append_queue', { keys: [track.key] })
                  .then(() => onNotice(`已将「${track.title}」设为下一首播放。`))
                  .catch(onError)
              }
            />
          )
        ) : (
          <div className="discover-playlist-grid">
            {(items as MusicCollection[]).map((item) => {
              const sourceName = sources.find(
                (value) => value.source === item.reference?.source
              )?.name
              return kind === 'album' ? (
                <AlbumCard
                  key={JSON.stringify(item.reference)}
                  item={item}
                  sourceName={sourceName}
                  busy={playing || !isTauri()}
                  onOpen={open}
                  onPlay={(item) => void playCollection(item)}
                />
              ) : (
                <PlaylistCard
                  key={JSON.stringify(item.reference)}
                  item={item}
                  sourceName={sourceName}
                  busy={playing || !isTauri()}
                  onOpen={open}
                  onPlay={(item) => void playCollection(item)}
                />
              )
            })}
          </div>
        )
      ) : (
        <div className="search-empty">
          <Search className="size-9" aria-hidden="true" />
          <p>
            {!isTauri()
              ? '在桌面应用中搜索音乐'
              : visibleSources.some((value) => value.error || value.unavailable)
                ? '部分来源不可用，请查看来源状态并重试。'
                : '没有找到匹配结果'}
          </p>
          <span>试试其他关键词，或切换搜索类型。</span>
        </div>
      )}
      <InfiniteLoad more={more} busy={busy} onLoad={() => query.loadVisible(filter)} />
    </>
  )
}

export default function SearchPage({
  onError,
  onNotice
}: {
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}) {
  const { page } = useMusicNavigation()
  const [kind, setKind] = useState<SearchKind>('track')
  const [filter, setFilter] = useState('all')
  const [summary, setSummary] = useState('')
  const { preferences, statuses, revision, error } = useMusicSources()
  const { providers, error: providerError } = useResourceProviders()
  useEffect(() => {
    setFilter('all')
  }, [page.query])
  const sources = useMemo(
    () =>
      preferences
        ? [
            ...searchSources(
              preferences,
              statuses.map((status) => ({
                source: status.descriptor.source,
                enabled: status.enabled,
                search: status.descriptor.capabilities.includes('search')
              }))
            ).map((source) => {
              const status = statuses.find((value) => value.descriptor.source === source)
              return {
                source,
                name: status?.descriptor.displayName ?? source,
                unavailable: !status
                  ? '来源未安装'
                  : !status.enabled
                    ? '来源已停用'
                    : !status.descriptor.capabilities.includes('search')
                      ? '不支持搜索'
                      : undefined
              }
            }),
            ...(kind === 'track' ? providerSearchSources(providers, statuses) : [])
          ]
        : [],
    [preferences, statuses, providers, kind]
  )
  const android = isAndroid()
  const openGlobalSearch = () => window.dispatchEvent(new CustomEvent('nons-open-global-search'))

  return (
    <MusicPage className="search-page" aria-label="搜索音乐">
      {android && <MusicSearch pageMode />}
      {!android && (
        <MusicPageHeader
          title={page.query || '搜索音乐'}
          action={
            page.query ? (
              <ActionButton
                variant="ghost"
                size="icon-sm"
                className="text-muted-foreground hover:text-foreground"
                aria-label="修改搜索关键词"
                title="修改搜索关键词"
                onClick={openGlobalSearch}
              >
                <Search className="size-4" aria-hidden="true" />
              </ActionButton>
            ) : undefined
          }
        >
          {!page.query && <p>输入歌曲、歌手、歌单或专辑名称开始搜索。</p>}
        </MusicPageHeader>
      )}
      {error && <ErrorNotice error={error} />}
      {providerError && <ErrorNotice error={`音源：${providerError}`} />}
      {(!android || page.query) && (
        <Tabs
          value={kind}
          onValueChange={(value) => setKind(value as SearchKind)}
          className="gap-0"
        >
          <div className={android ? 'music-page-section-bar' : 'search-tabs-bar'}>
            {android ? <h2>搜索结果</h2> : <h2 className="sr-only">搜索结果</h2>}
            <TabsList className="music-tabs" aria-label="搜索结果类型">
              {categories.map(({ value, label, icon: Icon }) => (
                <TabsTab key={value} value={value}>
                  <Icon aria-hidden="true" />
                  {label}
                </TabsTab>
              ))}
            </TabsList>
            {!android && page.query && summary && (
              <p className="text-xs text-muted-foreground" title="来源数量仅统计已加载结果">
                {summary}
              </p>
            )}
          </div>
        </Tabs>
      )}
      {sources.length > 0 && page.query ? (
        <Results
          key={`${page.query}:${kind}:${revision}`}
          kind={kind}
          keyword={page.query}
          sources={sources}
          filter={filter}
          onFilterChange={setFilter}
          onSummaryChange={setSummary}
          onError={onError}
          onNotice={onNotice}
        />
      ) : !android || page.query ? (
        <div className="search-empty">
          <p>
            {page.query && isTauri() ? '正在读取音乐来源…' : '在左侧搜索入口输入关键词开始搜索。'}
          </p>
        </div>
      ) : null}
    </MusicPage>
  )
}
