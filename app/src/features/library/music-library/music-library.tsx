import { useEffect, useMemo } from 'react'
import { AnimatePresence, motion } from 'motion/react'
import { PlaylistMenu } from '@/features/library/playlist/playlist-menu'
import { ErrorNotice } from '@/components/error-notice'
import { Skeleton } from '@/components/ui/skeleton'
import { CollectionGridSkeleton } from '@/components/music/loading'
import { CollectionContent } from '@/features/library/collection/collection-content'
import { MusicPage } from '@/components/music/music-page'
import { CollectionHeader } from '@/features/library/collection/collection-header'
import { ActionButton } from '@/components/music/action-button'
import {
  BatchDownloadButton,
  BatchMenuButton,
  BatchToolbar
} from '@/components/music/batch-toolbar'
import { TrackList } from '@/components/music/track-list'
import { InfiniteLoad } from '@/components/music/infinite-load'
import type { MusicCollection } from '@/features/workspace/music-navigation'
import { cn } from '@/lib/utils'
import { useMotionPolicy } from '@/motion'
import { useLibraryViewState } from './library-view-state'
import { LibraryCollectionCards } from './music-library-parts'
import { PlaylistCarousel } from './playlist-carousel'
import { useMusicLibraryController } from './use-music-library-controller'

function isSameCollection(a: MusicCollection, b: MusicCollection) {
  if (a.reference && b.reference) {
    return (
      a.reference.source === b.reference.source &&
      a.reference.kind === b.reference.kind &&
      a.reference.id === b.reference.id
    )
  }
  return a.kind === b.kind && String(a.id) === String(b.id)
}

export default function MusicLibrary({
  onError,
  onNotice,
  readOnly = false
}: {
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
  readOnly?: boolean
}) {
  const { tab, setTab, viewMode, setReadOnly } = useLibraryViewState()
  const { mode: motionMode } = useMotionPolicy()
  const reducedMotion = motionMode === 'off'

  useEffect(() => {
    setReadOnly(readOnly)
  }, [readOnly, setReadOnly])

  useEffect(() => {
    if (tab === 'history') setTab('playlist')
  }, [setTab, tab])

  const lib = useMusicLibraryController({
    onError,
    onNotice,
    readOnly,
    externalTab: tab,
    onExternalTabChange: setTab,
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
    summaryBusy,
    summaryError,
    collection,
    showingDetail,
    playing,
    removing,
    list,
    listBusy,
    collections,
    detailList,
    detail,
    detailBusy,
    selection,
    liked,
    canEditCollection,
    openCollection,
    playCollection,
    playPage,
    append,
    removeFromPlaylist,
    removeSelected,
    retrySummary
  } = lib

  const playlistItems = useMemo(() => {
    const base = collections.items
    if (tab !== 'playlist' || !liked) return base
    const likedItem: MusicCollection = {
      ...liked,
      name: liked.name || '我喜欢的音乐'
    }
    return [likedItem, ...base.filter((item) => !isSameCollection(item, likedItem))]
  }, [collections.items, liked, tab])

  const isCarouselView = !showingDetail && tab === 'playlist' && viewMode === 'carousel'
  const showEmptyPlaylists = !playlistItems.length && !accountLoading && !summaryBusy && !listBusy
  const tabContentKey = tab === 'playlist' ? `playlist:${viewMode}` : tab

  return (
    <MusicPage aria-label="音乐库" className={cn(!showingDetail && 'library-home-page')}>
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
        <AnimatePresence mode="wait" initial={false}>
          <motion.div
            key={tabContentKey}
            className={cn(isCarouselView ? 'library-carousel-pane' : 'library-grid-pane')}
            initial={reducedMotion ? false : { opacity: 0, y: 18 }}
            animate={{ opacity: 1, y: 0 }}
            exit={
              reducedMotion
                ? { opacity: 0, transition: { duration: 0 } }
                : {
                    opacity: 0,
                    y: -12,
                    transition: { duration: 0.14, ease: [0.4, 0, 1, 1] }
                  }
            }
            transition={
              reducedMotion ? { duration: 0 } : { duration: 0.24, ease: [0.22, 1, 0.36, 1] }
            }
            style={{ willChange: reducedMotion ? undefined : 'transform, opacity' }}
          >
            {(accountError || summaryError || aggregate.error) && (
              <div className="px-6 pt-2">
                <ErrorNotice error={accountError ?? summaryError ?? aggregate.error} />
                {summaryError && (
                  <ActionButton size="sm" variant="ghost" onClick={retrySummary}>
                    重试
                  </ActionButton>
                )}
              </div>
            )}

            {accountLoading && !profile && !playlistItems.length ? (
              isCarouselView ? (
                <div className="flex flex-1 items-center justify-center">
                  <Skeleton className="size-60 rounded-2xl" />
                </div>
              ) : (
                <CollectionGridSkeleton />
              )
            ) : !profile &&
              !playlistItems.length &&
              (tab === 'playlist' ? showEmptyPlaylists : true) ? (
              <div
                className={cn('library-empty text-muted-foreground', isCarouselView && 'flex-1')}
              >
                <p>登录后查看收藏的歌单、专辑和艺人。</p>
                <ActionButton variant="secondary" onClick={() => navigate('accounts')}>
                  登录账号
                </ActionButton>
              </div>
            ) : tab === 'playlist' ? (
              playlistItems.length ? (
                isCarouselView ? (
                  <PlaylistCarousel
                    items={playlistItems}
                    centerFirst={!!liked}
                    busy={playing}
                    hasMore={!!profile && list.more}
                    loadingMore={listBusy}
                    onLoadMore={list.loadMore}
                    onOpen={openCollection}
                    onPlay={(item) => void playCollection(item)}
                  />
                ) : (
                  <LibraryCollectionCards
                    items={playlistItems}
                    busy={playing}
                    onOpen={openCollection}
                    onPlay={(item) => void playCollection(item)}
                  />
                )
              ) : listBusy || summaryBusy ? (
                isCarouselView ? (
                  <div className="flex flex-1 items-center justify-center">
                    <Skeleton className="size-60 rounded-2xl" />
                  </div>
                ) : (
                  <CollectionGridSkeleton />
                )
              ) : (
                <p
                  className={cn('library-empty text-muted-foreground', isCarouselView && 'flex-1')}
                >
                  没有符合条件的歌单。
                </p>
              )
            ) : listBusy && !list.items.length && !collections.items.length ? (
              <CollectionGridSkeleton artist={tab === 'artist'} />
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
                还没有收藏{tab === 'album' ? '专辑' : '艺人'}。
              </p>
            )}

            {profile && !isCarouselView && (
              <InfiniteLoad
                more={list.more}
                busy={listBusy}
                error={list.error}
                onLoad={list.loadMore}
              />
            )}
          </motion.div>
        </AnimatePresence>
      )}
    </MusicPage>
  )
}
