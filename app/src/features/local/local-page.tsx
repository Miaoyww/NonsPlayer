import { presentationKey } from '@/lib/runtime-cache'
import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { TrackListSkeleton, CollectionGridSkeleton } from '@/components/music/loading'
import { CollectionContent } from '@/features/library/collection/collection-content'
import { CollectionHeader } from '@/features/library/collection/collection-header'
import { ArtistCard } from '@/features/library/artist/artist-card'
import { TrackArtists } from '@/components/music/music-links'
import { useCallback, useEffect, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { Tabs } from '@base-ui/react/tabs'
import { ContextMenu } from '@base-ui/react/context-menu'
import {
  Tabs as MusicTabs,
  TabsList,
  TabsTab,
  TabsPanel
} from '@/components/animate-ui/components/base/tabs'
import { Disc3, FolderOpen, ListMusic, Mic2, Music2, Play, Plus, Search, X } from 'lucide-react'
import { isAndroid } from '@/lib/platform'
import { nativeCall, errorText, usePlayer, type Track } from '@/lib/player'
import { localCollection, playLocalEntity, type LocalEntity } from '@/features/local/local-library'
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
import { useMusicNavigation } from '@/features/workspace/music-navigation'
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

const categories = [
  { value: 'song', label: '音乐', icon: Music2 },
  { value: 'artist', label: '艺术家', icon: Mic2 },
  { value: 'album', label: '专辑', icon: Disc3 },
  { value: 'playlist', label: '歌单', icon: ListMusic }
] as const
type Kind = (typeof categories)[number]['value']
interface Props {
  refresh: number
  importing: boolean
  onImport: () => void
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}
interface ResultProps {
  sectionTitle?: string
  kind: Kind
  keyword: string
  refresh: number
  onError: Props['onError']
  onNotice: Props['onNotice']
  list: ReturnType<typeof useLocalResults>
}
function useLocalResults(kind: Kind, keyword: string, refresh: number) {
  const loader = useCallback(
    async (offset: number) => {
      const page = await (kind === 'song'
        ? nativeCall<{ items: Track[]; more: boolean }>('local_entity_tracks', {
            kind: 'song',
            id: '',
            keyword,
            offset
          })
        : nativeCall<{ items: LocalEntity[]; more: boolean }>('local_entities', {
            kind,
            keyword,
            offset
          }))
      return { ...page, metadata: true as const }
    },
    [kind, keyword, refresh]
  )
  return usePagedList<Track | LocalEntity, true>(loader, kind === 'song' ? 100 : 30, isTauri(), {
    cacheKey: presentationKey('local', kind, keyword)
  })
}

function BrowseResults(props: Omit<ResultProps, 'list'>) {
  const list = useLocalResults(props.kind, props.keyword, props.refresh)
  return <Results {...props} list={list} />
}

function Results({ sectionTitle, kind, keyword, list, onError, onNotice }: ResultProps) {
  const { navigate } = useMusicNavigation()
  const player = usePlayer('index', 'queue')
  const [playing, setPlaying] = useState(false)
  async function play(item: LocalEntity) {
    if (playing) return
    setPlaying(true)
    try {
      if (await playLocalEntity(item.kind, item.id)) onNotice('已将前 1000 首歌曲加入播放队列。')
    } catch (cause) {
      reportCaughtError('app/src/features/local/local-page.tsx', cause)

      onError(cause)
    } finally {
      setPlaying(false)
    }
  }
  const tracks = list.items as Track[]
  const openEntity = (item: LocalEntity) =>
    navigate(
      item.kind === 'artist'
        ? 'local-artist'
        : item.kind === 'album'
          ? 'local-album'
          : 'local-playlist',
      '',
      localCollection(item)
    )
  const artistCard = (item: LocalEntity) => (
    <ArtistCard
      key={item.id}
      name={item.name}
      cover={item.cover}
      meta={`${item.trackCount} 首音乐${item.subtitle ? ` · ${item.subtitle}` : ''}`}
      onOpen={() => openEntity(item)}
      menu={<ArtistAvatarContextItems artistId={item.id} artistName={item.name} />}
    />
  )
  if (sectionTitle && !list.items.length && !list.busy && !list.error) return null
  const content = (
    <>
      {list.busy && !list.items.length ? (
        kind === 'song' ? (
          <TrackListSkeleton online={false} />
        ) : (
          <CollectionGridSkeleton artist={kind === 'artist'} />
        )
      ) : list.items.length > 0 ? (
        kind === 'song' ? (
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
                  .map((t) => t.key),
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
            {(list.items as LocalEntity[]).map((item) => {
              const open = () => openEntity(item)
              if (kind === 'artist') {
                return artistCard(item)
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
                  <button type="button" className="library-cover-title" onClick={open}>
                    {item.name}
                  </button>
                  <p className="library-cover-subtitle">
                    {item.trackCount} 首音乐{item.subtitle && ` · ${item.subtitle}`}
                  </p>
                </>
              )
              const openFolder =
                item.kind === 'album' && !isAndroid()
                  ? () =>
                      void nativeCall('open_local_entity_folder', {
                        kind: 'album',
                        id: item.id
                      }).catch(onError)
                  : undefined
              return openFolder ? (
                <ContextMenu.Root key={item.id}>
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
                <article key={item.id} className="library-cover-card">
                  {body}
                </article>
              )
            })}
          </div>
        )
      ) : (
        !list.error && (
          <div className="library-empty" role="status">
            <Music2 aria-hidden="true" />
            <p>
              {list.busy
                ? '正在读取…'
                : keyword
                  ? '没有找到匹配结果'
                  : kind === 'playlist'
                    ? '创建歌单，整理你喜欢的本地音乐'
                    : '打开音乐文件，或添加音乐文件夹'}
            </p>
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

function LocalSearchResults({
  keyword,
  refresh,
  onError,
  onNotice
}: Omit<ResultProps, 'kind' | 'list'>) {
  const [resultKind, setResultKind] = useState('all')
  const song = useLocalResults('song', keyword, refresh)
  const artist = useLocalResults('artist', keyword, refresh)
  const album = useLocalResults('album', keyword, refresh)
  const lists = { song, artist, album }
  const empty = Object.values(lists).every(
    (list) => list.metadata && !list.busy && !list.error && !list.more && !list.items.length
  )
  if (empty) {
    return (
      <div className="search-empty" role="status">
        <Search aria-hidden="true" />
        <p>没有找到与“{keyword}”匹配的本地音乐、艺术家或专辑</p>
        <span>试试其他关键词，或添加音乐文件和文件夹。</span>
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
      <TabsList className="music-tabs local-search-nav" aria-label="本地搜索结果类型">
        {[{ value: 'all', label: '所有', icon: Search }, ...categories.slice(0, 3)].map(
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
          {categories.slice(0, 3).map(({ value, label }) => (
            <Results
              key={value}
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
        {categories.slice(0, 3).map(({ value }) => (
          <TabsPanel key={value} value={value} transition={{ duration: 0.15 }}>
            <Results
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

interface LocalSearchFormProps {
  mobile: boolean
  value: string
  hasQuery: boolean
  onChange: (value: string) => void
  onSubmit: () => void
  onClear: () => void
}

function LocalSearchForm({
  mobile,
  value,
  hasQuery,
  onChange,
  onSubmit,
  onClear
}: LocalSearchFormProps) {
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
        aria-label="搜索本地音乐、艺术家或专辑"
        placeholder={mobile ? '搜索本地音乐' : '搜索音乐、艺术家、专辑'}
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
          className={mobile ? 'mobile-search-clear' : undefined}
          aria-label="清除本地搜索"
          onClick={onClear}
        >
          <X className={mobile ? 'size-4' : undefined} aria-hidden="true" />
        </ActionButton>
      )}
      {!mobile && <Search aria-hidden="true" />}
    </form>
  )
}

export default function LocalPage({ refresh, importing, onImport, onError, onNotice }: Props) {
  const mobile = isAndroid()
  const { page, navigate } = useMusicNavigation()
  const [kind, setKind] = useState<Kind>('song')
  const [input, setInput] = useState(page.query)
  const [revision, setRevision] = useState(0)
  const [creating, setCreating] = useState(false)
  const [name, setName] = useState('')
  const [saving, setSaving] = useState(false)
  const [dialogError, setDialogError] = useState<string>()
  useEffect(() => setDialogError(undefined), [creating])
  useEffect(() => {
    setInput(page.query)
  }, [page.query])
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
  const loader = useCallback(
    (offset: number) =>
      nativeCall<{ items: Track[]; more: boolean }>('local_entity_tracks', {
        kind: collection?.kind ?? 'song',
        id: collection?.localId ?? '',
        keyword: '',
        offset
      }),
    [collection?.kind, collection?.localId, refresh, revision]
  )
  const list = usePagedList<Track>(loader, 100, isTauri() && !!collection, {
    cacheKey: presentationKey('local-detail', collection?.kind, collection?.localId)
  })
  const selection = useTrackBatch(list.items)
  const player = usePlayer('index', 'queue')
  const [playing, setPlaying] = useState(false)
  async function play() {
    if (!collection || playing) return
    setPlaying(true)
    try {
      if (await playLocalEntity(collection.kind, collection.localId!))
        onNotice('已将前 1000 首歌曲加入播放队列。')
    } catch (cause) {
      reportCaughtError('app/src/features/local/local-page.tsx', cause)

      onError(cause)
    } finally {
      setPlaying(false)
    }
  }
  async function save() {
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
      setRevision((v) => v + 1)
      setCreating(false)
    } catch (cause) {
      reportCaughtError('app/src/features/local/local-page.tsx', cause)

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
  const categoryTools = !page.query ? (
    <>
      {kind === 'artist' && <ArtistAvatarCompletionButton onError={onError} onNotice={onNotice} />}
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
  ) : null
  const showMobileTools = !page.query && (kind === 'artist' || kind === 'playlist')
  return (
    <ArtistAvatarActionsProvider onError={onError} onNotice={onNotice}>
      <MusicPage aria-label="本地音乐" className="local-page">
        {collection ? (
          <CollectionContent
            key={`${collection.kind}:${collection.localId ?? collection.id}`}
            hasMore={list.more}
            searchable={!selection.active}
          >
            <CollectionHeader
              collection={collection}
              total={collection.trackCount}
              busy={playing}
              disabled={playing || !isTauri() || !list.items.length}
              onPlay={() => void play()}
              cover={
                <Cover
                  cover={collection.cover || list.items[0]?.cover}
                  className={`library-detail-cover ${collection.kind === 'artist' ? 'rounded-full' : 'rounded-xl'}`}
                />
              }
              credits={
                collection.kind === 'album' && collection.subtitle && list.items[0] ? (
                  <TrackArtists track={{ ...list.items[0], artist: collection.subtitle }} />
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
                        disabled={playing || !isTauri() || !list.items.length}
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
              />
            )}
            {list.busy && !list.items.length ? (
              <TrackListSkeleton online={false} />
            ) : list.items.length > 0 ? (
              <TrackList
                tracks={list.items}
                key={`${collection.kind}:${collection.localId ?? collection.id}`}
                searchable={!selection.active}
                sortable
                hasMore={list.more}
                busy={!isTauri()}
                selection={selection.active ? selection.selection : undefined}
                currentKey={player.index === null ? undefined : player.queue[player.index]?.key}
                onPlay={(index, tracks) => {
                  const start = index >= 1000 ? index : 0
                  void nativeCall('play_queue', {
                    keys: tracks.slice(start, start + 1000).map((t) => t.key),
                    index: index - start
                  }).catch(onError)
                }}
                onAppend={(track) =>
                  void nativeCall('append_queue', { keys: [track.key] }).catch(onError)
                }
              />
            ) : (
              !list.error && (
                <div className="library-empty">
                  {list.busy ? <TrackListSkeleton online={false} /> : '这里还没有歌曲。'}
                </div>
              )
            )}
            <InfiniteLoad
              more={list.more}
              busy={list.busy}
              error={list.error}
              onLoad={list.loadMore}
            />
          </CollectionContent>
        ) : (
          <>
            <MusicPageHeader title="本地音乐">
              <p>熟悉的收藏，随时聆听。</p>
            </MusicPageHeader>
            {mobile && (
              <div className="local-folder-actions">
                <FolderManager onImport={onImport} importing={importing} />
                <LocalSearchForm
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
                setKind(value as Kind)
                if (page.query) navigate('local')
              }}
            >
              <div
                className="local-tabs-row"
                data-kind={mobile ? (page.query ? 'search' : kind) : undefined}
              >
                <TabsList className="music-tabs" aria-label="本地音乐分类">
                  {categories.map(({ value, label, icon: Icon }) => (
                    <TabsTab key={value} value={value}>
                      <Icon aria-hidden="true" />
                      {label}
                    </TabsTab>
                  ))}
                </TabsList>
                {!mobile && (
                  <LocalSearchForm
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
                    <ActionButton
                      variant="ghost"
                      disabled={importing || !isTauri()}
                      onClick={onImport}
                    >
                      <Plus aria-hidden="true" />
                      打开文件
                    </ActionButton>
                    <FolderManager />
                  </div>
                )}
              </div>
              {page.query ? (
                <LocalSearchResults
                  key={`${page.query}:${version}`}
                  keyword={page.query}
                  refresh={version}
                  onError={onError}
                  onNotice={onNotice}
                />
              ) : (
                categories.map(({ value }) => (
                  <Tabs.Panel key={value} value={value}>
                    <BrowseResults
                      kind={value}
                      keyword=""
                      refresh={version}
                      onError={onError}
                      onNotice={onNotice}
                    />
                  </Tabs.Panel>
                ))
              )}
            </MusicTabs>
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
                void save()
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
