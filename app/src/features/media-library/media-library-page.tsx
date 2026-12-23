import { presentationKey } from '@/lib/runtime-cache'
import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { CollectionGridSkeleton, TextSkeleton, TrackListSkeleton } from '@/components/music/loading'
import { CollectionContent } from '@/features/library/collection/collection-content'
import { CollectionHeader } from '@/features/library/collection/collection-header'
import { ArtistCard } from '@/features/library/artist/artist-card'
import { TrackArtists } from '@/components/music/music-links'
import { useCallback, useEffect, useMemo, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { ContextMenu } from '@base-ui/react/context-menu'
import {
  Tabs as MusicTabs,
  TabsList,
  TabsTab,
  TabsPanel
} from '@/components/animate-ui/components/base/tabs'
import {
  Cable,
  Disc3,
  FolderOpen,
  Heart,
  ListMusic,
  Mic2,
  Music2,
  Play,
  Plus,
  RefreshCw,
  Search,
  X
} from 'lucide-react'
import { isAndroid } from '@/lib/platform'
import { nativeCall, errorText, usePlayer, type Track } from '@/lib/player'
import { localCollection, type LocalEntity } from '@/features/local/local-library'
import { usePagedList } from '@/lib/use-paged-list'
import { FolderManager } from '@/features/local/folder-manager'
import { Input } from '@/components/ui/input'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription
} from '@/components/ui/dialog'
import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'
import { ActionButton } from '@/components/music/action-button'
import { BatchMenuButton, BatchToolbar, useTrackBatch } from '@/components/music/batch-toolbar'
import { Cover } from '@/components/music/cover'
import { TrackList } from '@/components/music/track-list'
import { InfiniteLoad } from '@/components/music/infinite-load'
import { CreateAggregatePlaylist } from '@/features/aggregate/aggregate-page'
import {
  ArtistAvatarActionsProvider,
  ArtistAvatarContextItems,
  ArtistAvatarDetailMenu
} from '@/features/local/artist-avatar/actions'
import { ArtistAvatarCompletionButton } from '@/features/local/artist-avatar/completion-dialog'
import { subscribeFavoriteChanges } from '@/features/music/change-events'
import {
  loadMediaEntities,
  loadMediaFavorites,
  loadMediaTracks,
  mediaLibraryCacheKey,
  playMediaCollection,
  refreshMediaLibrary,
  type MediaLibraryTab
} from './api'
import {
  LOCAL_MEDIA_LIBRARY_PROVIDER,
  mediaLibraryTabKinds,
  providerIdentity,
  useMediaLibraryProvider,
  useMediaLibraryProviders,
  type MediaLibraryProvider
} from './providers'

interface Props {
  refresh: number
  importing: boolean
  onImport: () => void
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}

interface ResultProps {
  provider: MediaLibraryProvider
  sectionTitle?: string
  kind: MediaLibraryTab
  keyword: string
  refresh: number
  onError: Props['onError']
  onNotice: Props['onNotice']
  list: ReturnType<typeof useMediaResults>
}

const localTabs = [
  { value: 'song', label: '音乐', icon: Music2 },
  { value: 'artist', label: '艺术家', icon: Mic2 },
  { value: 'album', label: '专辑', icon: Disc3 },
  { value: 'playlist', label: '歌单', icon: ListMusic }
] as const
const favoriteTab = { value: 'favorite', label: '喜欢', icon: Heart } as const

function tabsFor(provider: MediaLibraryProvider | null) {
  if (!provider) return []
  const all = [...localTabs, favoriteTab]
  return mediaLibraryTabKinds(provider).map((kind) => all.find((item) => item.value === kind)!)
}

function useMediaResults(
  provider: MediaLibraryProvider,
  kind: MediaLibraryTab,
  keyword: string,
  refresh: number
) {
  const loader = useCallback(
    async (offset: number) => {
      const page =
        kind === 'favorite'
          ? await loadMediaFavorites(provider, offset)
          : kind === 'song'
            ? await loadMediaTracks(provider, keyword, offset)
            : await loadMediaEntities(provider, kind, keyword, offset)
      return { ...page, metadata: true as const }
    },
    [provider, kind, keyword, refresh]
  )
  return usePagedList<Track | MusicCollection, true>(
    loader,
    kind === 'song' || kind === 'favorite' ? 100 : 30,
    isTauri(),
    {
      cacheKey: mediaLibraryCacheKey(provider, kind, keyword),
      refreshKey: refresh
    }
  )
}

function emptyMessage(provider: MediaLibraryProvider, kind: MediaLibraryTab, keyword: string) {
  if (keyword) return '没有找到匹配结果'
  if (provider.kind === 'local')
    return kind === 'playlist' ? '创建歌单，整理你喜欢的本地音乐' : '打开音乐文件，或添加音乐文件夹'
  switch (kind) {
    case 'favorite':
      return '还没有喜欢的歌曲。'
    case 'playlist':
      return '这个媒体库还没有歌单。'
    case 'artist':
      return '这个媒体库还没有艺术家。'
    case 'album':
      return '这个媒体库还没有专辑。'
    default:
      return '这个媒体库还没有歌曲。'
  }
}

function BrowseResults(props: Omit<ResultProps, 'list'>) {
  const list = useMediaResults(props.provider, props.kind, props.keyword, props.refresh)
  return <Results {...props} list={list} />
}

function Results({ provider, sectionTitle, kind, keyword, list, onError, onNotice }: ResultProps) {
  const { navigate } = useMusicNavigation()
  const player = usePlayer('index', 'queue')
  const [playing, setPlaying] = useState(false)
  async function play(item: MusicCollection) {
    if (playing) return
    setPlaying(true)
    try {
      if (await playMediaCollection(provider, item)) onNotice('已将前 1000 首歌曲加入播放队列。')
    } catch (cause) {
      reportCaughtError('app/src/features/media-library/media-library-page.tsx', cause)

      onError(cause)
    } finally {
      setPlaying(false)
    }
  }
  const tracks = list.items as Track[]
  const entities = list.items as MusicCollection[]
  const openEntity = (item: MusicCollection) => {
    if (provider.kind === 'local')
      navigate(
        item.kind === 'artist'
          ? 'local-artist'
          : item.kind === 'album'
            ? 'local-album'
            : 'local-playlist',
        '',
        item
      )
    else navigate('collection', '', item)
  }
  if (sectionTitle && !list.items.length && !list.busy && !list.error) return null
  const trackKind = kind === 'song' || kind === 'favorite'
  const content = (
    <>
      {list.busy && !list.items.length ? (
        trackKind ? (
          <TrackListSkeleton online={provider.kind !== 'local'} />
        ) : (
          <CollectionGridSkeleton artist={kind === 'artist'} />
        )
      ) : list.items.length > 0 ? (
        trackKind ? (
          <TrackList
            tracks={tracks}
            hasMore={list.more}
            sortable
            busy={!isTauri()}
            currentKey={player.index === null ? undefined : player.queue[player.index]?.key}
            onPlay={(index, tracks) =>
              void nativeCall('play_queue', {
                keys: tracks
                  .slice(index >= 1000 ? index : 0, (index >= 1000 ? index : 0) + 1000)
                  .map((track) => track.key),
                index: index >= 1000 ? 0 : index
              }).catch(onError)
            }
            onAppend={(track) =>
              void nativeCall('append_queue', { keys: [track.key] })
                .then(() => onNotice('已设为下一首播放。'))
                .catch(onError)
            }
          />
        ) : (
          <div className="library-cover-grid">
            {entities.map((item) => {
              const entryKey = item.reference
                ? JSON.stringify(item.reference)
                : `${item.kind}:${item.localId ?? item.id}`
              const open = () => openEntity(item)
              if (kind === 'artist') {
                const artistId = item.localId ?? String(item.id)
                return (
                  <ArtistCard
                    key={entryKey}
                    name={item.name}
                    cover={item.cover}
                    meta={`${item.trackCount} 首音乐${item.subtitle ? ` · ${item.subtitle}` : ''}`}
                    onOpen={open}
                    menu={
                      provider.kind === 'local' ? (
                        <ArtistAvatarContextItems artistId={artistId} artistName={item.name} />
                      ) : undefined
                    }
                  />
                )
              }
              const body = (
                <>
                  <div className="library-cover-art">
                    <button
                      type="button"
                      className="library-cover-open"
                      onClick={open}
                      aria-label={`打开${item.name}`}
                    >
                      <Cover cover={item.cover} className="aspect-square w-full" />
                    </button>
                    <ActionButton
                      size="icon-lg"
                      className="library-cover-play"
                      disabled={playing || !isTauri() || !item.trackCount}
                      aria-label={`播放${item.name}`}
                      onClick={() => void play(item)}
                    >
                      <Play aria-hidden="true" />
                    </ActionButton>
                  </div>
                  <button
                    type="button"
                    className={`library-cover-title${kind === 'playlist' ? ' playlist-title' : ''}`}
                    onClick={open}
                  >
                    {item.name}
                  </button>
                  <p className="library-cover-subtitle">
                    {item.trackCount} 首音乐{item.subtitle && ` · ${item.subtitle}`}
                  </p>
                </>
              )
              const openFolder =
                provider.kind === 'local' && item.kind === 'album' && !isAndroid() && item.localId
                  ? () =>
                      void nativeCall('open_local_entity_folder', {
                        kind: 'album',
                        id: item.localId
                      }).catch(onError)
                  : undefined
              return openFolder ? (
                <ContextMenu.Root key={entryKey} disabled={isAndroid()}>
                  <ContextMenu.Trigger render={<article className="library-cover-card" />}>
                    {body}
                  </ContextMenu.Trigger>
                  <ContextMenu.Portal>
                    <ContextMenu.Positioner className="z-[70]" sideOffset={4}>
                      <ContextMenu.Popup
                        className="song-context-menu"
                        aria-label={`${item.name} 的菜单`}
                      >
                        <ContextMenu.Item
                          disabled={!isTauri() || !item.trackCount}
                          onClick={openFolder}
                        >
                          <FolderOpen aria-hidden="true" />
                          打开文件所在位置
                        </ContextMenu.Item>
                      </ContextMenu.Popup>
                    </ContextMenu.Positioner>
                  </ContextMenu.Portal>
                </ContextMenu.Root>
              ) : (
                <article key={entryKey} className="library-cover-card">
                  {body}
                </article>
              )
            })}
          </div>
        )
      ) : (
        !list.error && (
          <div className="library-empty" role="status">
            {kind === 'favorite' ? <Heart aria-hidden="true" /> : <Music2 aria-hidden="true" />}
            <p>{list.busy ? '正在读取…' : emptyMessage(provider, kind, keyword)}</p>
          </div>
        )
      )}
      <InfiniteLoad more={list.more} busy={list.busy} error={list.error} onLoad={list.loadMore} />
    </>
  )
  return sectionTitle ? (
    <section className="local-result-section">
      <h2 className="mb-4 text-xl font-semibold">{sectionTitle}</h2>
      {content}
    </section>
  ) : (
    content
  )
}

export function MediaSearchResults({
  provider,
  keyword,
  refresh,
  onError,
  onNotice
}: Omit<ResultProps, 'kind' | 'list'>) {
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
        {[{ value: 'all', label: '所有', icon: Search }, ...localTabs.slice(0, 3)].map(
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
          {localTabs.slice(0, 3).map(({ value, label }) => (
            <Results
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
        {localTabs.slice(0, 3).map(({ value }) => (
          <TabsPanel key={value} value={value} transition={{ duration: 0.15 }}>
            <Results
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

interface SearchFormProps {
  mobile: boolean
  value: string
  hasQuery: boolean
  onChange: (value: string) => void
  onSubmit: () => void
  onClear: () => void
}

function MediaSearchForm({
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

export default function MediaLibraryPage({
  refresh,
  importing,
  onImport,
  onError,
  onNotice
}: Props) {
  const { providers, loading: providersLoading, error: providersError } = useMediaLibraryProviders()
  const { provider, select, pending } = useMediaLibraryProvider(providers, providersLoading)
  const mobile = isAndroid()
  const { page, navigate } = useMusicNavigation()
  const [kind, setKind] = useState<MediaLibraryTab>('song')
  const [input, setInput] = useState(page.query)
  const [revision, setRevision] = useState(0)
  const [favoriteRevision, setFavoriteRevision] = useState(0)
  const [creating, setCreating] = useState(false)
  const [name, setName] = useState('')
  const [saving, setSaving] = useState(false)
  const [dialogError, setDialogError] = useState<string>()
  useEffect(() => setDialogError(undefined), [creating])
  useEffect(() => {
    setInput(page.query)
  }, [page.query])
  const tabs = useMemo(() => tabsFor(provider), [provider])
  useEffect(() => {
    if (tabs.length && !tabs.some((item) => item.value === kind)) setKind('song')
  }, [tabs, kind])
  useEffect(() => {
    if (provider?.kind !== 'adapter') return
    const source = provider.source
    return subscribeFavoriteChanges((change) => {
      if (change.source === source) setFavoriteRevision((value) => value + 1)
    })
  }, [provider])

  const initialCollection = page.view !== 'local' ? page.collection : undefined
  const [detail, setDetail] = useState<{ identity: string; item: LocalEntity }>()
  const identity = `${initialCollection?.kind}:${initialCollection?.localId}`
  useEffect(() => {
    if (!initialCollection || !isTauri()) return
    let disposed = false
    void nativeCall<LocalEntity>('local_entity_detail', {
      kind: initialCollection.kind,
      id: initialCollection.localId
    })
      .then((item) => {
        if (!disposed) setDetail({ identity, item })
      })
      .catch(onError)
    return () => {
      disposed = true
    }
  }, [initialCollection, identity, refresh, revision, onError])
  const collection =
    detail?.identity === identity ? localCollection(detail.item) : initialCollection
  const detailLoader = useCallback(
    (offset: number) =>
      nativeCall<{ items: Track[]; more: boolean }>('local_entity_tracks', {
        kind: collection?.kind ?? 'song',
        id: collection?.localId ?? '',
        keyword: '',
        offset
      }),
    [collection?.kind, collection?.localId, refresh, revision]
  )
  const detailList = usePagedList<Track>(detailLoader, 100, isTauri() && !!collection, {
    cacheKey: presentationKey('local-detail', collection?.kind, collection?.localId)
  })
  const selection = useTrackBatch(detailList.items)
  const player = usePlayer('index', 'queue')
  const [playing, setPlaying] = useState(false)
  async function playDetail() {
    if (!collection || playing) return
    setPlaying(true)
    try {
      if (await playMediaCollection(LOCAL_MEDIA_LIBRARY_PROVIDER, collection))
        onNotice('已将前 1000 首歌曲加入播放队列。')
    } catch (cause) {
      reportCaughtError('app/src/features/media-library/media-library-page.tsx', cause)

      onError(cause)
    } finally {
      setPlaying(false)
    }
  }
  async function savePlaylist() {
    if (saving) return
    setSaving(true)
    setDialogError(undefined)
    try {
      const id = await nativeCall<string>('create_local_playlist', { name })
      navigate('local-playlist', '', {
        id: 0,
        localId: id,
        reference: null,
        kind: 'playlist',
        playlistType: 'local',
        name: name.trim(),
        cover: '',
        subtitle: '',
        trackCount: 0
      })
      setRevision((value) => value + 1)
      setCreating(false)
    } catch (cause) {
      reportCaughtError('app/src/features/media-library/media-library-page.tsx', cause)

      setDialogError(errorText(cause))
    } finally {
      setSaving(false)
    }
  }
  const version = refresh + revision
  const submitSearch = () => navigate('local', input.trim())
  const clearSearch = () => {
    setInput('')
    if (page.query) navigate('local')
  }
  const changeProvider = (next: MediaLibraryProvider) => {
    if (!provider || provider.key === next.key) return
    select(next)
    setKind('song')
    setInput('')
    setRevision((value) => value + 1)
    if (page.query) navigate('local')
  }
  const refreshProvider = () => {
    if (!provider) return
    refreshMediaLibrary(provider)
    setRevision((value) => value + 1)
  }
  const categoryTools =
    !page.query && provider ? (
      provider.kind === 'local' ? (
        <>
          {kind === 'artist' && (
            <ArtistAvatarCompletionButton onError={onError} onNotice={onNotice} />
          )}
          {kind === 'playlist' && (
            <>
              <ActionButton
                variant="outline"
                disabled={!isTauri()}
                onClick={() => {
                  setName('')
                  setCreating(true)
                }}
              >
                <Plus aria-hidden="true" />
                创建歌单
              </ActionButton>
              <CreateAggregatePlaylist variant="outline" onError={onError} />
            </>
          )}
        </>
      ) : (
        <ActionButton variant="ghost" disabled={!isTauri()} onClick={refreshProvider}>
          <RefreshCw aria-hidden="true" />
          刷新
        </ActionButton>
      )
    ) : null
  const showMobileTools =
    !page.query &&
    !!provider &&
    (provider.kind === 'local' ? kind === 'artist' || kind === 'playlist' : true)

  return (
    <ArtistAvatarActionsProvider onError={onError} onNotice={onNotice}>
      <MusicPage aria-label="媒体库" className="local-page media-library-page">
        {collection ? (
          <CollectionContent
            key={`${collection.kind}:${collection.localId ?? collection.id}`}
            hasMore={detailList.more}
            searchable={!selection.active}
          >
            <CollectionHeader
              collection={collection}
              total={collection.trackCount}
              busy={playing}
              disabled={playing || !isTauri() || !detailList.items.length}
              onPlay={() => void playDetail()}
              cover={
                <Cover
                  cover={collection.cover || detailList.items[0]?.cover}
                  className={`library-detail-cover ${collection.kind === 'artist' ? 'rounded-full' : 'rounded-xl'}`}
                />
              }
              credits={
                collection.kind === 'album' && collection.subtitle && detailList.items[0] ? (
                  <TrackArtists track={{ ...detailList.items[0], artist: collection.subtitle }} />
                ) : undefined
              }
              actions={
                <>
                  <BatchMenuButton
                    batch={selection.active}
                    onBatch={() => (selection.active ? selection.exit() : selection.enter())}
                  />
                  {collection.kind === 'album' ? (
                    !isAndroid() && (
                      <ActionButton
                        variant="ghost"
                        disabled={playing || !isTauri() || !detailList.items.length}
                        onClick={() =>
                          void nativeCall('open_local_entity_folder', {
                            kind: 'album',
                            id: collection.localId
                          }).catch(onError)
                        }
                      >
                        <FolderOpen aria-hidden="true" />
                        打开文件夹
                      </ActionButton>
                    )
                  ) : collection.kind === 'artist' ? (
                    <ArtistAvatarDetailMenu
                      artistId={collection.localId!}
                      artistName={collection.name}
                    />
                  ) : null}
                </>
              }
            />
            {selection.active && (
              <BatchToolbar
                tracks={selection.selectedTracks}
                busy={!isTauri()}
                onInvert={selection.invert}
                onDone={selection.exit}
                onError={onError}
                onNotice={onNotice}
              />
            )}
            {detailList.busy && !detailList.items.length ? (
              <TrackListSkeleton online={false} />
            ) : detailList.items.length > 0 ? (
              <TrackList
                tracks={detailList.items}
                key={`${collection.kind}:${collection.localId ?? collection.id}`}
                searchable={!selection.active}
                sortable
                hasMore={detailList.more}
                busy={!isTauri()}
                selection={selection.active ? selection.selection : undefined}
                batch={{
                  active: selection.active,
                  onToggle: () => (selection.active ? selection.exit() : selection.enter())
                }}
                currentKey={player.index === null ? undefined : player.queue[player.index]?.key}
                onPlay={(index, tracks) => {
                  const start = index >= 1000 ? index : 0
                  void nativeCall('play_queue', {
                    keys: tracks.slice(start, start + 1000).map((track) => track.key),
                    index: index - start
                  }).catch(onError)
                }}
                onAppend={(track) =>
                  void nativeCall('append_queue', { keys: [track.key] }).catch(onError)
                }
              />
            ) : (
              !detailList.error && (
                <div className="library-empty">
                  {detailList.busy ? <TrackListSkeleton online={false} /> : '这里还没有歌曲。'}
                </div>
              )
            )}
            <InfiniteLoad
              more={detailList.more}
              busy={detailList.busy}
              error={detailList.error}
              onLoad={detailList.loadMore}
            />
          </CollectionContent>
        ) : (
          <>
            <MusicPageHeader title="媒体库">
              <p>浏览本机与已连接服务器上的音乐。</p>
            </MusicPageHeader>
            {providersError && (
              <div className="mb-4">
                <ErrorNotice error={providersError} />
              </div>
            )}
            <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
              <div
                role="group"
                aria-label="媒体库提供者"
                className="flex flex-wrap items-center gap-2"
              >
                {providers.map((item) => (
                  <ActionButton
                    key={item.key}
                    size="sm"
                    variant={provider?.key === item.key ? 'secondary' : 'ghost'}
                    aria-pressed={provider?.key === item.key}
                    disabled={!provider && item.key !== 'local'}
                    onClick={() => changeProvider(item)}
                  >
                    {item.name}
                  </ActionButton>
                ))}
              </div>
              <ActionButton variant="ghost" size="sm" onClick={() => navigate('accounts')}>
                <Cable aria-hidden="true" />
                管理连接
              </ActionButton>
            </div>
            {pending || !provider ? (
              <TextSkeleton />
            ) : (
              <>
                {mobile && (
                  <div className="local-folder-actions">
                    {provider.kind === 'local' && (
                      <FolderManager onImport={onImport} importing={importing} />
                    )}
                    <MediaSearchForm
                      mobile
                      value={input}
                      hasQuery={Boolean(page.query)}
                      onChange={setInput}
                      onSubmit={submitSearch}
                      onClear={clearSearch}
                    />
                  </div>
                )}
                <MusicTabs
                  className="gap-0"
                  value={kind}
                  onValueChange={(value) => {
                    setKind(value as MediaLibraryTab)
                    if (page.query) navigate('local')
                  }}
                >
                  <div
                    className="local-tabs-row"
                    data-kind={mobile ? (page.query ? 'search' : kind) : undefined}
                  >
                    <TabsList className="music-tabs" aria-label="媒体库分类">
                      {tabs.map(({ value, label, icon: Icon }) => (
                        <TabsTab key={value} value={value}>
                          <Icon aria-hidden="true" />
                          {label}
                        </TabsTab>
                      ))}
                    </TabsList>
                    {!mobile && (
                      <MediaSearchForm
                        mobile={false}
                        value={input}
                        hasQuery={Boolean(page.query)}
                        onChange={setInput}
                        onSubmit={submitSearch}
                        onClear={clearSearch}
                      />
                    )}
                    {mobile ? (
                      showMobileTools && <div className="local-tabs-tools">{categoryTools}</div>
                    ) : (
                      <div className="local-tabs-tools">
                        {categoryTools}
                        {provider.kind === 'local' && (
                          <>
                            <ActionButton
                              variant="ghost"
                              disabled={importing || !isTauri()}
                              onClick={onImport}
                            >
                              <Plus aria-hidden="true" />
                              打开文件
                            </ActionButton>
                            <FolderManager />
                          </>
                        )}
                      </div>
                    )}
                  </div>
                  {page.query ? (
                    <MediaSearchResults
                      key={`${providerIdentity(provider)}:${page.query}:${version}`}
                      provider={provider}
                      keyword={page.query}
                      refresh={version}
                      onError={onError}
                      onNotice={onNotice}
                    />
                  ) : (
                    tabs.map(({ value }) => (
                      <TabsPanel
                        key={`${providerIdentity(provider)}:${value}:${
                          value === 'favorite' ? favoriteRevision : ''
                        }`}
                        value={value}
                      >
                        <BrowseResults
                          key={`${providerIdentity(provider)}:${value}:${version}:${
                            value === 'favorite' ? favoriteRevision : ''
                          }`}
                          provider={provider}
                          kind={value}
                          keyword=""
                          refresh={value === 'favorite' ? version + favoriteRevision : version}
                          onError={onError}
                          onNotice={onNotice}
                        />
                      </TabsPanel>
                    ))
                  )}
                </MusicTabs>
              </>
            )}
          </>
        )}
        <Dialog
          open={creating}
          onOpenChange={(open) => {
            if (!open && !saving) setCreating(false)
          }}
        >
          <DialogContent>
            <DialogHeader>
              <DialogTitle>创建歌单</DialogTitle>
              <DialogDescription>给喜欢的音乐一个名字。</DialogDescription>
            </DialogHeader>
            <form
              onSubmit={(event) => {
                event.preventDefault()
                void savePlaylist()
              }}
              className="flex flex-col gap-4"
            >
              <Input
                autoFocus
                aria-label="歌单名称"
                value={name}
                maxLength={100}
                onChange={(event) => setName(event.target.value)}
              />
              {dialogError && <ErrorNotice error={dialogError} />}
              <ActionButton type="submit" disabled={saving || !name.trim()}>
                {saving ? '正在创建…' : '创建'}
              </ActionButton>
            </form>
          </DialogContent>
        </Dialog>
      </MusicPage>
    </ArtistAvatarActionsProvider>
  )
}
