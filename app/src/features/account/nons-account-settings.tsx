import { ActivityCalendar, type Activity } from 'react-activity-calendar'
import { Loader2, Play, RefreshCw, Search, UserRound } from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import { ActionButton } from '@/components/music/action-button'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { reportCaughtError } from '@/lib/diagnostics'
import { AggregateCover } from '@/features/aggregate/aggregate-cover'
import {
  useAggregateLibrary,
  aggregateCollection,
  playAggregate,
  type AggregatePlaylist
} from '@/features/aggregate/aggregate-library'
import { formatListeningDuration } from '@/features/library/music-library/listening-statistics'
import { useTheme } from '@/features/settings/appearance/use-theme'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import {
  bindNonsProvider,
  clearNonsAccountError,
  refreshNonsAccount,
  setNonsDisplayProvider,
  useNonsAccount
} from './nons-account-store'
import { refreshNonsSync, useNonsAccountSync, type ListeningDay } from './nons-sync-store'
import { NonsOAuthProviderIcon, type NonsAccountProvider } from './nons-oauth-provider'

const providers: { id: NonsAccountProvider; label: string }[] = [
  { id: 'google', label: 'Google' },
  { id: 'github', label: 'Github' }
]

const calendarLabels = {
  months: ['1月', '2月', '3月', '4月', '5月', '6月', '7月', '8月', '9月', '10月', '11月', '12月'],
  weekdays: ['日', '一', '二', '三', '四', '五', '六'],
  totalCount: '过去一年共 {{count}} 次播放',
  legend: { less: '少', more: '多' }
}

const calendarTheme = {
  light: [
    'oklch(0.94 0 0)',
    'oklch(0.9 0.04 264)',
    'oklch(0.82 0.08 264)',
    'oklch(0.7 0.13 264)',
    'oklch(0.56 0.2 264)'
  ],
  dark: [
    'oklch(0.26 0 0)',
    'oklch(0.32 0.06 264)',
    'oklch(0.42 0.1 264)',
    'oklch(0.56 0.14 264)',
    'oklch(0.72 0.16 264)'
  ]
}

function dayKey(date: Date) {
  const year = date.getFullYear()
  const month = String(date.getMonth() + 1).padStart(2, '0')
  const day = String(date.getDate()).padStart(2, '0')
  return `${year}-${month}-${day}`
}

function activityLevel(plays: number) {
  if (plays <= 0) return 0
  if (plays <= 2) return 1
  if (plays <= 5) return 2
  if (plays <= 10) return 3
  return 4
}

function buildCalendar(days: ListeningDay[]) {
  const byDay = new Map(days.map((item) => [item.day, item]))
  const end = new Date()
  end.setHours(12, 0, 0, 0)
  const start = new Date(end)
  start.setDate(end.getDate() - 364)
  const activities: Activity[] = []
  for (let index = 0; index < 365; index++) {
    const date = new Date(start)
    date.setDate(start.getDate() + index)
    const key = dayKey(date)
    const plays = byDay.get(key)?.plays ?? 0
    activities.push({ date: key, count: plays, level: activityLevel(plays) })
  }
  return activities
}

function useCalendarColorScheme() {
  const [theme] = useTheme()
  const [systemDark, setSystemDark] = useState(false)
  useEffect(() => {
    const media = window.matchMedia('(prefers-color-scheme: dark)')
    const update = () => setSystemDark(media.matches)
    update()
    media.addEventListener('change', update)
    return () => media.removeEventListener('change', update)
  }, [])
  return theme === 'dark' || (theme === 'system' && systemDark) ? 'dark' : 'light'
}

function SyncedPlaylistCard({
  playlist,
  onOpen,
  onPlay
}: {
  playlist: AggregatePlaylist
  onOpen: () => void
  onPlay: () => void
}) {
  return (
    <article className="library-cover-card">
      <div className="library-cover-art">
        <button
          className="library-cover-open"
          onClick={onOpen}
          aria-label={`打开 ${playlist.name}`}
        >
          <AggregateCover playlist={playlist} />
        </button>
        <ActionButton
          size="icon-lg"
          className="library-cover-play"
          aria-label={`播放 ${playlist.name}`}
          title="播放整个聚合歌单"
          onClick={onPlay}
        >
          <Play aria-hidden="true" />
        </ActionButton>
      </div>
      <button className="library-cover-title" onClick={onOpen} title={playlist.name}>
        {playlist.name}
      </button>
      <p className="library-cover-subtitle">聚合歌单 · {playlist.trackCount} 首</p>
    </article>
  )
}

export function NonsAccountSettings() {
  const account = useNonsAccount()
  const sync = useNonsAccountSync()
  const { playlists, reload: reloadPlaylists } = useAggregateLibrary()
  const { navigate } = useMusicNavigation()
  const colorScheme = useCalendarColorScheme()
  const [pendingBind, setPendingBind] = useState<NonsAccountProvider | null>(null)
  const [pendingDisplay, setPendingDisplay] = useState<NonsAccountProvider | null>(null)
  const [refreshing, setRefreshing] = useState(false)
  const [localError, setLocalError] = useState('')
  const [playlistQuery, setPlaylistQuery] = useState('')
  const user = account.status === 'authenticated' ? account.user : null

  useEffect(() => {
    if (pendingBind && user?.providers.includes(pendingBind)) setPendingBind(null)
    if (pendingDisplay && user?.provider === pendingDisplay) setPendingDisplay(null)
    if (account.status === 'authenticated' && account.error) {
      setPendingBind(null)
      setPendingDisplay(null)
    }
  }, [account, pendingBind, pendingDisplay, user])

  const aggregatePlaylists = useMemo(
    () => playlists.filter((playlist) => playlist.playlistType === 'aggregate'),
    [playlists]
  )
  const visiblePlaylists = useMemo(() => {
    const query = playlistQuery.trim().toLocaleLowerCase()
    if (!query) return aggregatePlaylists
    return aggregatePlaylists.filter((playlist) =>
      playlist.name.toLocaleLowerCase().includes(query)
    )
  }, [aggregatePlaylists, playlistQuery])
  const listeningDays = sync.data?.listeningDays ?? []
  const calendar = useMemo(() => buildCalendar(listeningDays), [listeningDays])
  const secondsByDay = useMemo(
    () => new Map(listeningDays.map((item) => [item.day, item.seconds])),
    [listeningDays]
  )
  const calendarTotals = useMemo(
    () =>
      calendar.reduce(
        (total, activity) => ({
          plays: total.plays + activity.count,
          seconds: total.seconds + (secondsByDay.get(activity.date) ?? 0)
        }),
        { plays: 0, seconds: 0 }
      ),
    [calendar, secondsByDay]
  )

  if (!user) return null
  const busy = pendingBind !== null || pendingDisplay !== null
  const boundCount = user.providers.length

  async function bind(provider: NonsAccountProvider) {
    if (busy) return
    setPendingBind(provider)
    setLocalError('')
    clearNonsAccountError()
    try {
      await bindNonsProvider(provider)
    } catch (cause) {
      reportCaughtError('app/src/features/account/nons-account-settings.tsx', cause)
      setLocalError(cause instanceof Error ? cause.message : String(cause))
      setPendingBind(null)
    }
  }

  async function display(provider: NonsAccountProvider) {
    if (busy) return
    setPendingDisplay(provider)
    setLocalError('')
    clearNonsAccountError()
    try {
      await setNonsDisplayProvider(provider)
    } catch (cause) {
      reportCaughtError('app/src/features/account/nons-account-settings.tsx', cause)
      setLocalError(cause instanceof Error ? cause.message : String(cause))
      setPendingDisplay(null)
    }
  }

  async function refresh() {
    if (refreshing) return
    setRefreshing(true)
    setLocalError('')
    try {
      await Promise.all([refreshNonsAccount(), reloadPlaylists()])
    } catch (cause) {
      reportCaughtError('app/src/features/account/nons-account-settings.tsx', cause)
      setLocalError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setRefreshing(false)
    }
  }

  const message = localError || account.error || sync.error
  return (
    <>
      <section
        className="flex flex-col gap-5 rounded-lg bg-muted/40 p-6"
        aria-label="当前 Nons 账号"
      >
        <div className="flex flex-wrap items-center gap-4">
          <span className="flex size-16 shrink-0 items-center justify-center overflow-hidden rounded-full bg-muted">
            {user.avatar ? (
              <img src={user.avatar} alt="" className="size-full object-cover" />
            ) : (
              <UserRound className="size-7 text-muted-foreground" aria-hidden="true" />
            )}
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="truncate text-xl font-bold">{user.displayName}</h2>
            <p className="mt-1 text-xs text-muted-foreground">
              Nons 账号 · 当前显示 {user.provider === 'google' ? 'Google' : 'Github'} 资料
            </p>
          </div>
          <Button variant="outline" size="sm" disabled={refreshing} onClick={() => void refresh()}>
            <RefreshCw className={refreshing ? 'animate-spin' : undefined} aria-hidden="true" />
            刷新账户
          </Button>
        </div>
        <div className="grid gap-3 sm:grid-cols-2">
          {providers.map((provider) => {
            const bound = user.providers.includes(provider.id)
            const displayed = user.provider === provider.id
            const canBind = !bound && boundCount === 1
            return (
              <div
                key={provider.id}
                className="flex items-center gap-3 rounded-xl border border-border px-4 py-3"
              >
                <span className="flex size-10 shrink-0 items-center justify-center rounded-full bg-muted">
                  <NonsOAuthProviderIcon provider={provider.id} className="size-5" />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="flex items-center gap-2 text-sm font-semibold">
                    {provider.label}
                    {bound && (
                      <span className="rounded-full bg-muted px-2 py-0.5 text-[11px] font-medium text-muted-foreground">
                        {displayed ? '当前显示' : '已绑定'}
                      </span>
                    )}
                  </span>
                  <span className="mt-1 block text-xs text-muted-foreground">
                    {bound
                      ? displayed
                        ? '账户卡片使用此平台资料'
                        : '已绑定到当前 Nons 账号'
                      : canBind
                        ? '可绑定到当前 Nons 账号'
                        : '请先绑定另一个平台'}
                  </span>
                </span>
                {bound && !displayed && (
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => void display(provider.id)}
                  >
                    {pendingDisplay === provider.id && (
                      <Loader2 className="size-3.5 animate-spin" aria-hidden="true" />
                    )}
                    设为显示
                  </Button>
                )}
                {canBind && (
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={busy}
                    onClick={() => void bind(provider.id)}
                  >
                    {pendingBind === provider.id && (
                      <Loader2 className="size-3.5 animate-spin" aria-hidden="true" />
                    )}
                    绑定
                  </Button>
                )}
              </div>
            )
          })}
        </div>
        {message ? (
          <p role="alert" className="text-sm text-destructive">
            {message}
          </p>
        ) : null}
      </section>

      <section className="flex flex-col gap-5" aria-label="同步信息">
        <div className="flex flex-wrap items-center gap-2">
          <h2 className="text-xl font-bold">同步信息</h2>
          <p className="mr-auto text-sm text-muted-foreground">
            {sync.status === 'syncing'
              ? '正在同步聚合歌单与听歌记录…'
              : sync.syncedAt
                ? `上次同步：${new Date(sync.syncedAt).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })}`
                : '登录后自动同步聚合歌单与听歌记录'}
          </p>
          <Button
            variant="outline"
            size="sm"
            disabled={sync.status === 'syncing'}
            onClick={() => void refreshNonsSync()}
          >
            <RefreshCw
              className={sync.status === 'syncing' ? 'animate-spin' : undefined}
              aria-hidden="true"
            />
            立即同步
          </Button>
        </div>

        <section className="rounded-lg bg-muted/40 p-6" aria-label="已同步的聚合歌单">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <h3 className="text-sm font-semibold">已同步的聚合歌单</h3>
              <p className="mt-1 text-xs text-muted-foreground">
                共 {aggregatePlaylists.length} 个，自动保持最新
              </p>
            </div>
            <div className="relative w-full sm:w-64">
              <Search
                className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground"
                aria-hidden="true"
              />
              <Input
                aria-label="搜索聚合歌单"
                placeholder="搜索聚合歌单"
                value={playlistQuery}
                onChange={(event) => setPlaylistQuery(event.target.value)}
                className="pl-9"
              />
            </div>
          </div>
          {visiblePlaylists.length ? (
            <div className="nons-account-playlists mt-5">
              {visiblePlaylists.map((playlist) => (
                <SyncedPlaylistCard
                  key={playlist.id}
                  playlist={playlist}
                  onOpen={() => navigate('aggregate-playlist', '', aggregateCollection(playlist))}
                  onPlay={() =>
                    void playAggregate(playlist.id).catch((cause) =>
                      reportCaughtError('app/src/features/account/nons-account-settings.tsx', cause)
                    )
                  }
                />
              ))}
            </div>
          ) : (
            <p className="mt-5 text-sm text-muted-foreground">
              {playlistQuery.trim() ? '没有匹配的聚合歌单' : '暂无已同步的聚合歌单'}
            </p>
          )}
        </section>

        <section className="rounded-lg bg-muted/40 p-6" aria-label="听歌记录">
          <div className="flex flex-wrap items-end justify-between gap-3">
            <div>
              <h3 className="text-sm font-semibold">听歌记录</h3>
              <p className="mt-1 text-xs text-muted-foreground">过去一年的每日播放记录</p>
            </div>
            <p className="text-xs text-muted-foreground">
              {calendarTotals.plays.toLocaleString('zh-CN')} 次播放 ·{' '}
              {formatListeningDuration(calendarTotals.seconds)}
            </p>
          </div>
          <div className="mt-5 overflow-x-auto pb-1">
            <ActivityCalendar
              data={calendar}
              colorScheme={colorScheme}
              labels={calendarLabels}
              theme={calendarTheme}
              weekStart={1}
              showWeekdayLabels={['mon', 'wed', 'fri']}
              blockSize={12}
              blockMargin={4}
              blockRadius={3}
              fontSize={12}
              tooltips={{
                activity: {
                  text: (activity) =>
                    `${activity.date} · ${activity.count} 次播放 · ${formatListeningDuration(
                      secondsByDay.get(activity.date) ?? 0
                    )}`
                },
                colorLegend: { text: (level) => `活跃等级 ${level}` }
              }}
            />
          </div>
        </section>
      </section>
    </>
  )
}
