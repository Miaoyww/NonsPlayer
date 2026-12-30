import { ChevronRight, Loader2, RefreshCw, UserRound } from 'lucide-react'
import { useEffect, useMemo, useState } from 'react'
import { Button } from '@/components/ui/button'
import { useAggregateLibrary } from '@/features/aggregate/aggregate-library'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { reportCaughtError } from '@/lib/diagnostics'
import {
  bindNonsProvider,
  clearNonsAccountError,
  setNonsDisplayProvider,
  startNonsSignIn,
  useNonsAccount
} from './nons-account-store'
import { NonsOAuthProviderIcon, type NonsAccountProvider } from './nons-oauth-provider'
import { refreshNonsSync, useNonsAccountSync } from './nons-sync-store'

const providers: { id: NonsAccountProvider; label: string; loginLabel: string }[] = [
  { id: 'google', label: 'Google', loginLabel: '通过 Google 登录' },
  { id: 'github', label: 'Github', loginLabel: '通过 Github 登录' }
]

function NonsAnonymousCard() {
  const account = useNonsAccount()
  const [pending, setPending] = useState<NonsAccountProvider | null>(null)
  const [error, setError] = useState('')

  useEffect(() => {
    if (pending && account.status === 'authenticated') setPending(null)
    if (pending && account.status === 'anonymous' && account.error) setPending(null)
  }, [account.error, account.status, pending])

  async function signIn(provider: NonsAccountProvider) {
    if (pending) return
    setPending(provider)
    setError('')
    clearNonsAccountError()
    try {
      await startNonsSignIn(provider)
    } catch (cause) {
      reportCaughtError('app/src/features/account/nons-account-section.tsx', cause)
      setError(cause instanceof Error ? cause.message : String(cause))
      setPending(null)
    }
  }

  const message = error || (account.status === 'anonymous' ? account.error : '')
  return (
    <section
      aria-label="Nons 账号"
      className="flex flex-col gap-4 rounded-2xl border border-border bg-card p-5 text-card-foreground shadow-sm"
    >
      <div className="flex flex-col gap-4 sm:flex-row sm:items-center sm:justify-between">
        <div className="flex items-center gap-3">
          <span className="flex size-12 shrink-0 items-center justify-center rounded-full bg-muted">
            <UserRound className="size-6 text-muted-foreground" aria-hidden="true" />
          </span>
          <div className="min-w-0">
            <h2 className="text-base font-semibold">登录 Nons 账号</h2>
            <p className="mt-0.5 text-sm text-muted-foreground">
              同步聚合歌单与听歌记录，多设备保持一致。
            </p>
          </div>
        </div>
        <div className="flex flex-wrap gap-2">
          {providers.map((provider) => (
            <Button
              key={provider.id}
              type="button"
              variant="outline"
              size="sm"
              className="gap-2"
              disabled={pending !== null}
              onClick={() => void signIn(provider.id)}
            >
              {pending === provider.id ? (
                <Loader2 className="size-4 animate-spin" aria-hidden="true" />
              ) : (
                <NonsOAuthProviderIcon provider={provider.id} className="size-4" />
              )}
              {provider.loginLabel}
            </Button>
          ))}
        </div>
      </div>
      {message ? (
        <p role="alert" className="text-sm text-destructive">
          {message}
        </p>
      ) : null}
    </section>
  )
}

export function NonsAccountSection() {
  const account = useNonsAccount()
  const sync = useNonsAccountSync()
  const { playlists } = useAggregateLibrary()
  const { navigate } = useMusicNavigation()
  const [pendingBind, setPendingBind] = useState<NonsAccountProvider | null>(null)
  const [pendingDisplay, setPendingDisplay] = useState<NonsAccountProvider | null>(null)
  const [localError, setLocalError] = useState('')
  const user = account.status === 'authenticated' ? account.user : null

  useEffect(() => {
    if (pendingBind && user?.providers.includes(pendingBind)) setPendingBind(null)
    if (pendingDisplay && user?.provider === pendingDisplay) setPendingDisplay(null)
    if (account.status === 'authenticated' && account.error) {
      setPendingBind(null)
      setPendingDisplay(null)
    }
  }, [account, pendingBind, pendingDisplay, user])

  const aggregateCount = useMemo(
    () => playlists.filter((playlist) => playlist.playlistType === 'aggregate').length,
    [playlists]
  )

  if (account.status === 'loading') return null
  if (!user) return <NonsAnonymousCard />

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
      reportCaughtError('app/src/features/account/nons-account-section.tsx', cause)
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
      reportCaughtError('app/src/features/account/nons-account-section.tsx', cause)
      setLocalError(cause instanceof Error ? cause.message : String(cause))
      setPendingDisplay(null)
    }
  }

  const message = localError || account.error || sync.error
  const syncSummary =
    sync.status === 'syncing'
      ? '正在同步聚合歌单与听歌记录…'
      : sync.syncedAt
        ? `上次同步：${new Date(sync.syncedAt).toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' })}`
        : '登录后自动同步聚合歌单与听歌记录'

  return (
    <section
      aria-label="当前 Nons 账号"
      className="flex flex-col gap-5 rounded-2xl border border-border bg-card p-5 text-card-foreground shadow-sm"
    >
      <div className="flex flex-wrap items-center gap-4">
        <span className="flex size-14 shrink-0 items-center justify-center overflow-hidden rounded-full bg-muted">
          {user.avatar ? (
            <img src={user.avatar} alt="" className="size-full object-cover" />
          ) : (
            <UserRound className="size-6 text-muted-foreground" aria-hidden="true" />
          )}
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="truncate text-lg font-bold">{user.displayName}</h2>
            <span className="rounded-full bg-muted px-2 py-0.5 text-xs text-muted-foreground">
              Nons 账号
            </span>
          </div>
          <p className="mt-0.5 text-xs text-muted-foreground">
            当前显示 {user.provider === 'google' ? 'Google' : 'Github'} 资料
          </p>
        </div>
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

      <div className="grid gap-3 sm:grid-cols-2">
        {providers.map((provider) => {
          const bound = user.providers.includes(provider.id)
          const displayed = user.provider === provider.id
          const canBind = !bound && boundCount === 1
          return (
            <div
              key={provider.id}
              className="flex items-center gap-3 rounded-xl border border-border/80 bg-background/50 px-3.5 py-2.5"
            >
              <span className="flex size-9 shrink-0 items-center justify-center rounded-full bg-muted">
                <NonsOAuthProviderIcon provider={provider.id} className="size-4" />
              </span>
              <span className="min-w-0 flex-1">
                <span className="block truncate text-sm font-medium">{provider.label}</span>
                {!bound && (
                  <span className="block truncate text-xs text-muted-foreground">
                    {canBind ? '可绑定到当前 Nons 账号' : '请先绑定另一个平台'}
                  </span>
                )}
              </span>
              {bound && (
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy || displayed}
                  onClick={() => void display(provider.id)}
                >
                  {pendingDisplay === provider.id && (
                    <Loader2 className="size-3.5 animate-spin" aria-hidden="true" />
                  )}
                  {displayed ? '使用中' : '设为显示'}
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

      <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border/70 pt-3.5 text-sm">
        <div className="min-w-0 flex-1 text-muted-foreground">
          <span>{syncSummary}</span>
          <span className="mx-2 text-border" aria-hidden="true">
            ·
          </span>
          <span>已同步 {aggregateCount} 个聚合歌单</span>
        </div>
        <Button
          variant="ghost"
          size="sm"
          className="shrink-0 gap-1"
          onClick={() => navigate('local')}
        >
          查看媒体库
          <ChevronRight className="size-4" aria-hidden="true" />
        </Button>
      </div>

      {message ? (
        <p role="alert" className="text-sm text-destructive">
          {message}
        </p>
      ) : null}
    </section>
  )
}
