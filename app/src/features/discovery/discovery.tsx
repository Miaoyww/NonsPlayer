import { presentationKey } from '@/lib/runtime-cache'
import { reportCaughtError } from '@/lib/diagnostics'
import { ErrorNotice } from '@/components/error-notice'
import { Skeleton } from '@/components/ui/skeleton'
import { TrackListSkeleton, CollectionGridSkeleton, TextSkeleton } from '@/components/music/loading'
import { Tabs, TabsList, TabsTab, TabsPanel } from '@/components/animate-ui/components/base/tabs'
import { MusicPage, MusicPageHeader } from '@/components/music/music-page'
import { CollectionContextMenu } from '@/features/library/collection/collection-actions'
import { TrackArtists, TrackAlbum } from '@/components/music/music-links'
import { GreetingQuote } from '@/features/discovery/greeting-quote'
import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { isAndroid } from '@/lib/platform'
import {
  CalendarDays,
  ChevronDown,
  ChevronRight,
  Disc3,
  LayoutGrid,
  ListFilter,
  Pause,
  Play,
  Radio,
  RefreshCw,
  SkipForward,
  Sparkles,
  Tags,
  ThumbsDown,
  UserRound
} from 'lucide-react'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger
} from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import {
  nativeCall,
  errorText,
  usePlayer,
  getPlayer,
  retryPrivateFm,
  type Track
} from '@/lib/player'
import { usePagedList } from '@/lib/use-paged-list'
import { playLibraryCollection } from '@/features/library/shared/library-api'
import {
  createDiscoveryPlaylistLoader,
  discoveryCategories,
  discoveryTracks,
  discoveryRadar,
  dislikeTrack
} from '@/features/discovery/discovery-api'
import { useAccountProfile } from '@/features/account/account'
import { ActionButton } from '@/components/music/action-button'
import {
  BatchDownloadButton,
  BatchMenuButton,
  BatchToolbar,
  useTrackBatch
} from '@/components/music/batch-toolbar'
import { Cover } from '@/components/music/cover'
import { InfiniteLoad } from '@/components/music/infinite-load'
import { PlayButton } from '@/components/music/play-button'
import { PlaylistCard } from '@/features/library/playlist/playlist-card'
import { TrackList } from '@/components/music/track-list'
import { useMusicNavigation, type MusicCollection } from '@/features/workspace/music-navigation'

interface Category {
  name: string
  group: string
}
const radar: MusicCollection = {
  reference: null,
  id: 0,
  kind: 'playlist',
  name: '私人雷达',
  cover: '',
  subtitle: '根据听歌记录为你打造',
  trackCount: 0
}

function CategoryPicker({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  const [open, setOpen] = useState(false)
  const [categories, setCategories] = useState<Category[]>([])
  const [error, setError] = useState<string>()
  const [revision, setRevision] = useState(0)
  useEffect(() => {
    let disposed = false
    if (!open || !isTauri()) return
    setError(undefined)
    void discoveryCategories(revision > 0)
      .then((items) => {
        if (!disposed) setCategories(items)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/discovery/discovery.tsx', cause)

        if (!disposed) setError(errorText(cause))
      })
    return () => {
      disposed = true
    }
  }, [open, revision])
  const select = (name: string) => {
    onChange(name)
    setOpen(false)
  }
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger render={<Button variant="outline" className="rounded-full" />}>
        <ListFilter aria-hidden="true" />
        {value === '全部' ? '全部歌单' : value}
        <ChevronDown aria-hidden="true" />
      </DialogTrigger>
      <DialogContent className="discover-category-dialog">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Tags aria-hidden="true" />
            歌单分类
          </DialogTitle>
          <DialogDescription>选择你喜欢的音乐风格</DialogDescription>
        </DialogHeader>
        <div className="discover-category-scroll">
          <Button
            className="rounded-full"
            variant={value === '全部' ? 'default' : 'secondary'}
            aria-pressed={value === '全部'}
            onClick={() => select('全部')}
          >
            全部歌单
          </Button>
          {error ? (
            <div className="mt-5 text-sm text-destructive">
              <ErrorNotice error={error} />
              <Button variant="ghost" onClick={() => setRevision((v) => v + 1)}>
                重试
              </Button>
            </div>
          ) : !categories.length ? (
            isTauri() ? (
              <TextSkeleton />
            ) : (
              <p className="mt-5 text-sm text-muted-foreground">在桌面应用中查看歌单分类。</p>
            )
          ) : (
            [...new Set(categories.map((item) => item.group))].map((group) => (
              <section key={group} className="mt-6">
                <h3 className="mb-3 font-semibold">{group}</h3>
                <div className="flex flex-wrap gap-2">
                  {categories
                    .filter((item) => item.group === group)
                    .map((item) => (
                      <Button
                        key={item.name}
                        className="rounded-full"
                        variant={value === item.name ? 'default' : 'secondary'}
                        aria-pressed={value === item.name}
                        onClick={() => select(item.name)}
                      >
                        {item.name}
                      </Button>
                    ))}
                </div>
              </section>
            ))
          )}
        </div>
        <DialogFooter>
          <DialogClose render={<Button variant="outline" />}>关闭</DialogClose>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function PrivateFM({ onError }: { onError: (cause: unknown) => void }) {
  const profile = useAccountProfile()
  const account = profile ? `${profile.reference?.source ?? ''}:${profile.userId}` : undefined
  const player = usePlayer('index', 'privateFmError', 'privateFmSession', 'queue', 'status')
  const [tracks, setTracks] = useState<Track[]>([])
  const [error, setError] = useState<string>()
  const [busy, setBusy] = useState(false)
  const [revision, setRevision] = useState(0)
  const generation = useRef(0)
  const pending = useRef(false)
  useEffect(() => {
    const serial = ++generation.current
    pending.current = false
    setTracks([])
    setError(undefined)
    setBusy(false)
    if (!account || !isTauri()) return
    setBusy(true)
    void discoveryTracks('fm', revision > 0)
      .then((items) => {
        if (serial === generation.current) setTracks(items)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/discovery/discovery.tsx', cause)

        if (serial === generation.current) setError(errorText(cause))
      })
      .finally(() => {
        if (serial === generation.current) setBusy(false)
      })
    return () => {
      generation.current++
    }
  }, [account, revision])
  const current = player.index !== null ? player.queue[player.index] : undefined
  const active = !!current && player.privateFmSession != null
  const track = active ? current : tracks[0]
  const playing = active && player.status === 'playing'
  async function play() {
    if (pending.current || !track) return
    pending.current = true
    setBusy(true)
    const serial = generation.current
    try {
      if (active) await nativeCall('player_action', { action: playing ? 'pause' : 'resume' })
      else {
        await nativeCall('play_private_fm', { keys: tracks.map((item) => item.key) })
      }
    } catch (cause) {
      reportCaughtError('app/src/features/discovery/discovery.tsx', cause)

      if (serial === generation.current) onError(cause)
    } finally {
      if (serial === generation.current) {
        pending.current = false
        setBusy(false)
      }
    }
  }
  async function next(dislike = false) {
    if (pending.current || !track) return
    pending.current = true
    setBusy(true)
    setError(undefined)
    const serial = generation.current
    try {
      if (dislike) await dislikeTrack(track)
      if (serial !== generation.current) return
      if (active) {
        if (getPlayer().privateFmSession !== player.privateFmSession) return
        await nativeCall('player_action', { action: 'next' })
        return
      }
      const remaining = tracks.slice(tracks.findIndex((item) => item.key === track.key) + 1)
      const items = remaining.length ? remaining : await discoveryTracks('fm', true)
      if (serial !== generation.current) return
      const fresh = items.filter((item) => item.key !== track.key)
      if (!fresh.length) throw new Error('暂时没有新的 FM 歌曲，请重试。')
      setTracks(fresh)
      await nativeCall('play_private_fm', { keys: fresh.map((item) => item.key) })
    } catch (cause) {
      reportCaughtError('app/src/features/discovery/discovery.tsx', cause)

      if (serial === generation.current) setError(errorText(cause))
    } finally {
      if (serial === generation.current) {
        pending.current = false
        setBusy(false)
      }
    }
  }
  return (
    <article className="discover-fm" aria-busy={busy && !track}>
      {busy && !track ? (
        <Skeleton className="discover-fm-cover" />
      ) : (
        <Cover size="large" cover={track?.cover} className="discover-fm-cover" />
      )}
      <div className="discover-fm-info">
        <h2 title={track?.title}>
          {busy && !track ? <Skeleton className="h-7 w-3/4" /> : (track?.title ?? '你的下一首心动')}
        </h2>
        <div className="discover-fm-meta">
          <UserRound aria-hidden="true" />
          <div className="min-w-0">
            {busy && !track ? (
              <Skeleton className="h-4 w-36" />
            ) : track ? (
              <TrackArtists track={track} />
            ) : (
              '随你的音乐口味探索'
            )}
          </div>
        </div>
        <div className="discover-fm-meta">
          <Disc3 aria-hidden="true" />
          <div className="min-w-0">
            {busy && !track ? (
              <Skeleton className="h-4 w-24" />
            ) : track ? (
              <TrackAlbum track={track} />
            ) : (
              '私人 FM'
            )}
          </div>
        </div>
        {(error || (active && player.privateFmError)) && (
          <div className="text-xs text-destructive">
            <ErrorNotice error={error || player.privateFmError} />
            <ActionButton
              variant="ghost"
              size="sm"
              onClick={() => {
                setError(undefined)
                if (active) retryPrivateFm()
                else setRevision((v) => v + 1)
              }}
            >
              重试
            </ActionButton>
          </div>
        )}
        <div className="discover-fm-bottom">
          <div className="discover-fm-controls">
            <ActionButton
              variant="ghost"
              size="icon-lg"
              aria-label="不喜欢这首歌"
              disabled={busy || !track}
              onClick={() => void next(true)}
            >
              <ThumbsDown aria-hidden="true" />
            </ActionButton>
            <ActionButton
              className="discover-fm-play"
              size="icon-lg"
              aria-label={playing ? '暂停私人 FM' : '播放私人 FM'}
              disabled={busy || !track}
              onClick={() => void play()}
            >
              {playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
            </ActionButton>
            <ActionButton
              variant="ghost"
              size="icon-lg"
              aria-label="下一首私人 FM"
              disabled={busy || !track}
              onClick={() => void next()}
            >
              <SkipForward aria-hidden="true" />
            </ActionButton>
          </div>
          {!isAndroid() && (
            <span className="discover-fm-label">
              <Radio aria-hidden="true" />
              私人 FM
            </span>
          )}
        </div>
        {profile && !track && !error && !busy && (
          <p role="status" className="mt-2 text-sm text-muted-foreground">
            {
              <>
                暂时没有推荐歌曲。
                <ActionButton variant="ghost" size="sm" onClick={() => setRevision((v) => v + 1)}>
                  重试
                </ActionButton>
              </>
            }
          </p>
        )}
      </div>
    </article>
  )
}

export default function Discovery({
  source,
  onError,
  onNotice
}: {
  source?: string
  onError: (cause: unknown) => void
  onNotice: (message: string) => void
}) {
  const profile = useAccountProfile()
  const { page, navigate } = useMusicNavigation()
  const player = usePlayer('index', 'privateFmError', 'privateFmSession', 'queue', 'status')
  const current = player.index !== null ? player.queue[player.index] : undefined
  const [radarInfo, setRadarInfo] = useState<MusicCollection>(radar)
  useEffect(() => {
    let disposed = false
    setRadarInfo(radar)
    if (!profile || !isTauri()) return
    void discoveryRadar()
      .then((item) => {
        if (!disposed) setRadarInfo({ ...item, name: '私人雷达' })
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/discovery/discovery.tsx', cause)

        /* The shortcut remains available if its optional cover fails. */
      })
    return () => {
      disposed = true
    }
  }, [profile])
  const [category, setCategory] = useState('全部')
  const [order, setOrder] = useState('hot')
  const [revision, setRevision] = useState(0)
  const [playing, setPlaying] = useState(false)
  const pending = useRef(false)
  const section = page.query === 'square' ? 'square' : 'recommended'
  const daily = page.query === 'daily'
  const loader = useMemo(
    () =>
      createDiscoveryPlaylistLoader({
        section,
        category: section === 'square' ? category : '全部',
        order: section === 'square' ? order : 'hot',
        refresh: revision > 0
      }),
    [section, category, order, revision, profile]
  )
  const list = usePagedList(loader, 30, isTauri() && !daily, {
    cacheKey: presentationKey('discovery', source, profile?.reference, section, category, order)
  })
  const dailyLoader = useCallback(
    async () => ({
      items: await discoveryTracks('daily', revision > 0),
      more: false
    }),
    [profile, revision]
  )
  const songs = usePagedList(dailyLoader, 100, isTauri() && daily && !!profile, {
    cacheKey: presentationKey('daily', source, profile?.reference)
  })
  const selection = useTrackBatch(songs.items)
  async function play(item: MusicCollection) {
    if (pending.current) return
    pending.current = true
    setPlaying(true)
    try {
      if (await playLibraryCollection(item)) onNotice('已将前 1000 首歌曲加入播放队列。')
    } catch (cause) {
      reportCaughtError('app/src/features/discovery/discovery.tsx', cause)

      onError(cause)
    } finally {
      pending.current = false
      setPlaying(false)
    }
  }
  async function playDaily(next: boolean) {
    if (pending.current || !profile || !isTauri()) return
    pending.current = true
    setPlaying(true)
    try {
      const tracks = await discoveryTracks('daily')
      if (!tracks.length) throw new Error('今天还没有推荐歌曲，请稍后重试。')
      await nativeCall(next ? 'append_queue' : 'play_queue', {
        keys: tracks.map((track) => track.key),
        ...(next ? {} : { index: 0, origin: { kind: 'dailyRecommendation' } })
      })
      onNotice(next ? '已将每日推荐按顺序加入下一首播放。' : '已播放每日推荐并替换播放列表。')
    } catch (cause) {
      reportCaughtError('app/src/features/discovery/discovery.tsx', cause)

      onError(cause)
    } finally {
      pending.current = false
      setPlaying(false)
    }
  }
  const hour = new Date().getHours()
  const greeting = hour < 6 ? '夜深了' : hour < 12 ? '上午好' : hour < 18 ? '下午好' : '晚上好'
  const shortcuts = (
    <div className="discover-shortcuts">
      <CollectionContextMenu
        name="每日推荐"
        busy={playing}
        onPlay={profile ? () => void playDaily(false) : undefined}
        onNext={profile ? () => void playDaily(true) : undefined}
        render={
          <button
            type="button"
            className="discover-shortcut"
            onClick={() => navigate('discover', 'daily')}
          />
        }
      >
        {!isAndroid() && (
          <Cover size="small" cover={profile?.avatarUrl} className="discover-shortcut-cover" />
        )}
        <span className="discover-shortcut-copy">
          <span className="discover-shortcut-title">
            <CalendarDays aria-hidden="true" />
            <strong>每日推荐</strong>
          </span>
          <span className="discover-shortcut-desc">根据你的音乐口味</span>
        </span>
        <ChevronRight className="discover-shortcut-arrow" aria-hidden="true" />
      </CollectionContextMenu>
      <CollectionContextMenu
        item={radarInfo}
        busy={playing || !profile}
        render={
          <button
            type="button"
            className="discover-shortcut"
            onClick={() => navigate('collection', '', radarInfo)}
          />
        }
      >
        {!isAndroid() && <Cover cover={radarInfo.cover} className="discover-shortcut-cover" />}
        <span className="discover-shortcut-copy">
          <span className="discover-shortcut-title">
            <Radio aria-hidden="true" />
            <strong>私人雷达</strong>
          </span>
          <span className="discover-shortcut-desc">发现你独特的音乐品味</span>
        </span>
        <ChevronRight className="discover-shortcut-arrow" aria-hidden="true" />
      </CollectionContextMenu>
    </div>
  )
  return (
    <MusicPage className="discovery" aria-label="发现音乐">
      {daily ? (
        <>
          <header className="mb-8">
            <h1 className="library-heading">每日推荐</h1>
            <p className="mt-2 text-sm text-muted-foreground">根据你的音乐口味，每日更新。</p>
            {profile && (
              <div className="mt-4 flex items-center gap-2">
                <PlayButton
                  disabled={playing || !isTauri() || !songs.items.length}
                  onClick={() => void playDaily(false)}
                >
                  {playing ? '正在加载…' : '播放'}
                </PlayButton>
                <BatchMenuButton
                  batch={selection.active}
                  onBatch={() => (selection.active ? selection.exit() : selection.enter())}
                />
              </div>
            )}
          </header>
          {!profile ? (
            <div className="library-empty">
              <p>登录后发现今天为你推荐的音乐。</p>
              <ActionButton variant="secondary" onClick={() => navigate('accounts')}>
                登录账号
              </ActionButton>
            </div>
          ) : (
            <>
              {selection.active && (
                <BatchToolbar
                  tracks={selection.selectedTracks}
                  busy={playing}
                  onInvert={selection.invert}
                  onDone={selection.exit}
                  onError={onError}
                  onNotice={onNotice}
                >
                  <BatchDownloadButton
                    tracks={selection.selectedTracks}
                    onComplete={selection.exit}
                    onError={onError}
                    onNotice={onNotice}
                  />
                </BatchToolbar>
              )}
              {songs.busy && !songs.items.length ? (
                <TrackListSkeleton />
              ) : (
                <TrackList
                  tracks={songs.items}
                  sortable
                  busy={playing}
                  selection={selection.active ? selection.selection : undefined}
                  batch={{
                    active: selection.active,
                    onToggle: () => (selection.active ? selection.exit() : selection.enter())
                  }}
                  currentKey={current?.key}
                  onPlay={(index, tracks) =>
                    void nativeCall('play_queue', {
                      keys: tracks.map((t) => t.key),
                      index,
                      origin: { kind: 'dailyRecommendation' }
                    }).catch(onError)
                  }
                  onAppend={(track) =>
                    void nativeCall('append_queue', { keys: [track.key] })
                      .then(() => onNotice(`已将「${track.title}」设为下一首播放。`))
                      .catch(onError)
                  }
                />
              )}
              <InfiniteLoad
                more={songs.more}
                busy={songs.busy}
                error={songs.error}
                onLoad={songs.loadMore}
              />
            </>
          )}
        </>
      ) : (
        <>
          <MusicPageHeader title={`${greeting}${profile ? `，${profile.nickname}` : '，音乐相伴'}`}>
            <GreetingQuote />
          </MusicPageHeader>
          {isAndroid() ? (
            <>
              <div className="discover-featured">{shortcuts}</div>
              <div className="music-page-section-bar">
                <h2>私人 FM</h2>
              </div>
              <PrivateFM onError={onError} />
            </>
          ) : (
            <div className="discover-featured">
              {shortcuts}
              <PrivateFM onError={onError} />
            </div>
          )}
          <Tabs
            value={section}
            onValueChange={(value) => navigate('discover', value === 'square' ? 'square' : '')}
            className="gap-0"
          >
            <div className="music-page-section-bar">
              <h2>发现更多</h2>
              <TabsList className="music-tabs" aria-label="发现分类">
                <TabsTab value="recommended">
                  <Sparkles aria-hidden="true" />
                  推荐歌单
                </TabsTab>
                <TabsTab value="square">
                  <LayoutGrid aria-hidden="true" />
                  歌单广场
                </TabsTab>
              </TabsList>
              {!isAndroid() && (
                <ActionButton
                  variant="ghost"
                  size="icon"
                  aria-label="刷新歌单"
                  disabled={list.busy}
                  onClick={() => setRevision((v) => v + 1)}
                >
                  <RefreshCw aria-hidden="true" />
                </ActionButton>
              )}
            </div>
            <TabsPanel key={section} value={section} transition={{ duration: 0.15 }}>
              {section === 'square' && (
                <div className="discover-filters">
                  <CategoryPicker value={category} onChange={setCategory} />
                  <div className="flex gap-2">
                    <ActionButton
                      className="rounded-full"
                      variant={order === 'hot' ? 'default' : 'ghost'}
                      aria-pressed={order === 'hot'}
                      onClick={() => setOrder('hot')}
                    >
                      热门
                    </ActionButton>
                    <ActionButton
                      className="rounded-full"
                      variant={order === 'new' ? 'default' : 'ghost'}
                      aria-pressed={order === 'new'}
                      onClick={() => setOrder('new')}
                    >
                      最新
                    </ActionButton>
                  </div>
                </div>
              )}
              {list.busy && !list.items.length ? (
                <CollectionGridSkeleton />
              ) : list.items.length ? (
                <div className="discover-playlist-grid">
                  {list.items.map((item) => (
                    <PlaylistCard
                      key={item.id}
                      item={item}
                      busy={playing || !isTauri()}
                      onOpen={(value) => navigate('collection', '', value)}
                      onPlay={(value) => void play(value)}
                    />
                  ))}
                </div>
              ) : (
                !list.error && (
                  <p className="library-empty text-muted-foreground">
                    {isTauri() ? '暂时没有歌单。' : '在桌面应用中获取推荐歌单与歌单广场。'}
                  </p>
                )
              )}
              <InfiniteLoad
                more={list.more}
                busy={list.busy}
                error={list.error}
                onLoad={list.loadMore}
              />
            </TabsPanel>
          </Tabs>
        </>
      )}
    </MusicPage>
  )
}
