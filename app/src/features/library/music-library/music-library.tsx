// Layout and interaction adapted from YesPlayMusic src/views/library.vue.
// Copyright (c) 2020-2023 qier222, MIT. See notices/YesPlayMusic-LICENSE.txt.
import { UserRound } from 'lucide-react'
import { PlaylistMenu } from '@/features/library/playlist/playlist-menu'
import { CreateAggregatePlaylist } from '@/features/aggregate/aggregate-page'
import { ErrorNotice } from '@/components/error-notice'
import { Skeleton } from '@/components/ui/skeleton'
import { TrackListSkeleton, CollectionGridSkeleton } from '@/components/music/loading'
import { CollectionContent } from '@/features/library/collection/collection-content'
import { MusicPage } from '@/components/music/music-page'
import { CollectionHeader } from '@/features/library/collection/collection-header'
import { ListeningStatisticsCard } from '@/features/library/music-library/listening-statistics-card'
import { CreatePlaylist } from '@/features/library/playlist/create-playlist'
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/components/ui/select'
import { ActionButton } from '@/components/music/action-button'
import {
  BatchDownloadButton,
  BatchMenuButton,
  BatchToolbar
} from '@/components/music/batch-toolbar'
import { Cover } from '@/components/music/cover'
import { TrackList } from '@/components/music/track-list'
import { InfiniteLoad } from '@/components/music/infinite-load'
import type { PlaylistFilter } from '@/features/library/shared/library-api'
import { LikedMusicCard } from './liked-music-card'
import {
  LibraryCollectionCards,
  LibraryFeaturedSongs,
  PLAYLIST_FILTERS
} from './music-library-parts'
import { useMusicLibraryController } from './use-music-library-controller'

const DESKTOP_TABS = [
  { value: 'playlist', label: '歌单' },
  { value: 'album', label: '专辑' },
  { value: 'artist', label: '艺人' },
  { value: 'history', label: '听歌记录' }
] as const

export default function MusicLibrary({
  onError,
  onNotice,
  readOnly = false
}: {
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
  readOnly?: boolean
}) {
  const lib = useMusicLibraryController({
    onError,
    onNotice,
    readOnly,
    diagnosticTag: 'app/src/features/library/music-library/music-library.tsx'
  })
  const {
    profile,
    account,
    accountLoading,
    accountError,
    aggregate,
    navigate,
    currentKey,
    summary,
    summaryBusy,
    summaryError,
    tab,
    setTab,
    filter,
    setFilter,
    week,
    setWeek,
    collection,
    showingDetail,
    playing,
    removing,
    list,
    listBusy,
    collections,
    history,
    detailList,
    detail,
    detailBusy,
    selection,
    liked,
    featuredTracks,
    canEditCollection,
    canEditLiked,
    openCollection,
    playCollection,
    playPage,
    append,
    removeFromPlaylist,
    removeSelected,
    triggerRefresh,
    retrySummary
  } = lib

  return (
    <MusicPage aria-label="音乐库">
      {showingDetail && collection ? (
        <CollectionContent
          key={`${collection.kind}:${collection.id}`}
          hasMore={detail.more}
          searchable={!selection.active}
        >
          <CollectionHeader
            key={`header:${collection.kind}:${collection.id}`}
            collection={collection}
            description={detail.description}
            actions={
              collection.kind === 'playlist' ? (
                <PlaylistMenu
                  key={`${account?.source}:${account?.id}:${collection.id}`}
                  collection={collection}
                  busy={playing}
                  batch={selection.active}
                  onBatch={() => (selection.active ? selection.exit() : selection.enter())}
                  onError={onError}
                />
              ) : (
                <BatchMenuButton
                  batch={selection.active}
                  onBatch={() => (selection.active ? selection.exit() : selection.enter())}
                />
              )
            }
            total={detailList.metadata?.total ?? collection.trackCount}
            busy={playing}
            disabled={playing || !profile || detailBusy || !detail.tracks.length}
            onPlay={() => void playCollection(collection)}
          />
          {!profile ? (
            <div className="library-empty">
              <p>登录对应音乐来源后查看这个收藏。</p>
              <ActionButton variant="secondary" onClick={() => navigate('accounts')}>
                登录账号
              </ActionButton>
            </div>
          ) : detailBusy || detail.tracks.length ? (
            <>
              {selection.active && (
                <BatchToolbar
                  tracks={selection.selectedTracks}
                  busy={playing || removing}
                  onInvert={selection.invert}
                  onDone={selection.exit}
                  onError={onError}
                  onNotice={onNotice}
                  onRemove={canEditCollection ? removeSelected : undefined}
                  removeLabel={collection.kind === 'playlist' ? '从歌单删除' : '从列表删除'}
                  removeDisabled={removing || !selection.selectedCount}
                >
                  <BatchDownloadButton
                    tracks={selection.selectedTracks}
                    onComplete={selection.exit}
                    onError={onError}
                    onNotice={onNotice}
                  />
                </BatchToolbar>
              )}
              <TrackList
                key={`${collection.kind}:${collection.id}`}
                tracks={detail.tracks}
                loading={detailBusy && !detail.tracks.length}
                showLikes
                sortable
                searchable={!selection.active}
                hasMore={detail.more}
                currentKey={currentKey}
                busy={playing}
                selection={selection.active ? selection.selection : undefined}
                onPlay={(index, tracks) => playPage(tracks, index, { kind: 'liked' })}
                onAppend={append}
                removeLabel={collection.kind === 'playlist' ? '从歌单删除' : '从列表删除'}
                onRemove={
                  canEditCollection ? (track) => removeFromPlaylist(collection, track) : undefined
                }
              />
            </>
          ) : (
            <p className="library-empty">这里还没有歌曲。</p>
          )}
          {profile && (
            <InfiniteLoad
              more={detail.more}
              busy={detailBusy}
              error={detailList.error}
              onLoad={detailList.loadMore}
            />
          )}
        </CollectionContent>
      ) : (
        <>
          <header className="library-profile">
            <div className="library-profile-main">
              {profile?.avatarUrl ? (
                <Cover
                  size="small"
                  cover={profile.avatarUrl}
                  className="library-avatar rounded-full"
                />
              ) : (
                <UserRound className="library-avatar bg-muted p-2" aria-hidden="true" />
              )}
              <h1 className="library-heading">
                {profile ? `${profile.nickname}的音乐库` : '我的音乐库'}
              </h1>
            </div>
            <ListeningStatisticsCard revision={currentKey} />
          </header>
          {(accountLoading || accountError) && (
            <div
              role={accountError ? 'alert' : 'status'}
              className="mt-4 text-sm text-muted-foreground"
            >
              {accountError ?? <Skeleton className="h-4 w-32" />}
            </div>
          )}
          <div className="library-featured">
            <LikedMusicCard
              liked={liked}
              signedIn={!!profile}
              summary={summary}
              summaryBusy={summaryBusy}
              summaryError={summaryError}
              accountLoading={accountLoading}
              featuredTracks={featuredTracks}
              playing={playing}
              onOpen={openCollection}
              onPlay={(item, key) => void playCollection(item, key)}
              onError={onError}
            />
            <div className="library-featured-songs">
              <LibraryFeaturedSongs
                signedIn={!!profile}
                accountLoading={accountLoading}
                summary={summary}
                summaryBusy={summaryBusy}
                summaryError={summaryError}
                liked={liked}
                featuredTracks={featuredTracks}
                playing={playing}
                currentKey={currentKey}
                canEditLiked={canEditLiked}
                onLogin={() => navigate('accounts')}
                onRetry={retrySummary}
                onPlay={(item, key) => void playCollection(item, key)}
                onRemove={removeFromPlaylist}
              />
            </div>
          </div>
          <div className="library-tabs-row">
            <div className="library-tabs" aria-label="音乐收藏分类">
              <div className="library-playlist-tab" data-active={tab === 'playlist'}>
                <ActionButton
                  variant="ghost"
                  className="library-tab"
                  aria-pressed={tab === 'playlist'}
                  onClick={() => setTab('playlist')}
                >
                  {PLAYLIST_FILTERS.find((item) => item.value === filter)?.label}
                </ActionButton>
                <Select
                  items={PLAYLIST_FILTERS}
                  value={filter}
                  onValueChange={(value) => {
                    if (value) {
                      setFilter(value as PlaylistFilter)
                      setTab('playlist')
                    }
                  }}
                >
                  <SelectTrigger size="sm" aria-label="筛选歌单" className="library-filter-trigger">
                    <span className="sr-only">
                      <SelectValue />
                    </span>
                  </SelectTrigger>
                  <SelectContent alignItemWithTrigger={false}>
                    <SelectGroup>
                      {PLAYLIST_FILTERS.map((item) => (
                        <SelectItem key={item.value} value={item.value}>
                          {item.label}
                        </SelectItem>
                      ))}
                    </SelectGroup>
                  </SelectContent>
                </Select>
              </div>
              {DESKTOP_TABS.slice(1)
                .filter((item) => !readOnly || item.value !== 'history')
                .map((item) => (
                  <ActionButton
                    key={item.value}
                    variant="ghost"
                    className="library-tab"
                    data-active={tab === item.value}
                    aria-pressed={tab === item.value}
                    onClick={() => setTab(item.value)}
                  >
                    {item.label}
                  </ActionButton>
                ))}
            </div>
            <div className="flex items-center gap-2">
              {tab === 'playlist' && <CreateAggregatePlaylist onError={onError} />}
              {tab === 'playlist' && profile && !readOnly && (
                <CreatePlaylist onCreated={triggerRefresh} />
              )}
            </div>
          </div>
          <ErrorNotice error={aggregate.error} />
          {tab === 'history' && (
            <div className="mb-5 flex gap-2">
              <ActionButton
                variant={week ? 'secondary' : 'ghost'}
                size="sm"
                aria-pressed={week}
                onClick={() => setWeek(true)}
              >
                最近一周
              </ActionButton>
              <ActionButton
                variant={!week ? 'secondary' : 'ghost'}
                size="sm"
                aria-pressed={!week}
                onClick={() => setWeek(false)}
              >
                所有时间
              </ActionButton>
            </div>
          )}
          {accountLoading && !profile ? (
            <CollectionGridSkeleton />
          ) : !profile && !collections.items.length ? (
            <p className="library-empty text-muted-foreground">
              登录后查看收藏的歌单、专辑和艺人。
            </p>
          ) : listBusy && !list.items.length && !collections.items.length ? (
            tab === 'history' ? (
              <TrackListSkeleton sortable={false} />
            ) : (
              <CollectionGridSkeleton artist={tab === 'artist'} />
            )
          ) : tab === 'history' ? (
            history.tracks.length ? (
              <TrackList
                tracks={history.tracks}
                busy={playing}
                currentKey={currentKey}
                onPlay={(index) => playPage(history.tracks, index, { kind: 'history' })}
                onAppend={append}
              />
            ) : (
              <p className="library-empty text-muted-foreground">这段时间还没有听歌记录。</p>
            )
          ) : collections.items.length ? (
            <LibraryCollectionCards
              items={collections.items}
              busy={playing}
              includeArtists
              onOpen={openCollection}
              onPlay={(item) => void playCollection(item)}
            />
          ) : (
            <p className="library-empty text-muted-foreground">
              {tab === 'playlist'
                ? '没有符合筛选条件的歌单。'
                : `还没有收藏${tab === 'album' ? '专辑' : '艺人'}。`}
            </p>
          )}
          {profile && (
            <InfiniteLoad
              more={list.more}
              busy={listBusy}
              error={list.error}
              onLoad={list.loadMore}
            />
          )}
        </>
      )}
    </MusicPage>
  )
}
