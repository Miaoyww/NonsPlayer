import { Loader2 } from 'lucide-react'
import { useEffect, useState } from 'react'
import { motion } from 'motion/react'
import { Button } from '@/components/ui/button'
import { Card, CardDescription, CardFooter, CardHeader, CardTitle } from '@/components/ui/card'
import { reportCaughtError } from '@/lib/diagnostics'
import {
  bindNonsProvider,
  clearNonsAccountError,
  setNonsDisplayProvider,
  useNonsAccount
} from './nons-account-store'
import { NonsOAuthProviderIcon, type NonsAccountProvider } from './nons-oauth-provider'

const providers: { id: NonsAccountProvider; label: string }[] = [
  { id: 'google', label: 'Google' },
  { id: 'github', label: 'Github' }
]

export function NonsAccountSettings() {
  const account = useNonsAccount()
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

  const message = localError || account.error
  return (
    <motion.div
      initial={{ opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.2 }}
      className="w-full max-w-md"
    >
      <Card className="w-full gap-0 rounded-3xl border border-border bg-card p-0 shadow-2xl ring-0">
        <CardHeader className="p-8 pb-5 sm:p-10 sm:pb-6">
          <CardTitle className="text-[1.75rem] font-bold">Nons 账号</CardTitle>
          <CardDescription className="text-sm">管理绑定的登录平台与显示资料</CardDescription>
        </CardHeader>
        <CardFooter className="flex-col gap-3 bg-transparent px-8 pb-8 pt-2 sm:px-10 sm:pb-10 sm:pt-3">
          {providers.map((provider) => {
            const bound = user.providers.includes(provider.id)
            const displayed = user.provider === provider.id
            const canBind = !bound && boundCount === 1
            return (
              <div
                key={provider.id}
                className="flex w-full items-center gap-3 rounded-xl border border-border px-4 py-3"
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
                        ? '卡片使用此平台资料'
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
          {message ? (
            <p role="alert" className="w-full text-sm text-destructive">
              {message}
            </p>
          ) : null}
        </CardFooter>
      </Card>
    </motion.div>
  )
}
