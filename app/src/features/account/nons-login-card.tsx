import { Loader2 } from 'lucide-react'
import { useEffect, useState } from 'react'
import { motion } from 'motion/react'
import { useMotionPolicy } from '@/motion'
import { Button } from '@/components/ui/button'
import { Card, CardDescription, CardFooter, CardHeader, CardTitle } from '@/components/ui/card'
import { reportCaughtError } from '@/lib/diagnostics'
import { clearNonsAccountError, startNonsSignIn, useNonsAccount } from './nons-account-store'
import { NonsOAuthProviderIcon, type NonsAccountProvider } from './nons-oauth-provider'

const providers: { id: NonsAccountProvider; label: string }[] = [
  { id: 'google', label: '通过 Google 登录' },
  { id: 'github', label: '通过 Github 登录' }
]

function NonsOAuthButtons() {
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
      reportCaughtError('app/src/features/account/nons-login-card.tsx', cause)
      setError(cause instanceof Error ? cause.message : String(cause))
      setPending(null)
    }
  }

  const message = error || (account.status === 'anonymous' ? account.error : '')
  return (
    <div className="flex w-full flex-col gap-2">
      <div className="flex w-full flex-col gap-2">
        {providers.map((provider) => (
          <Button
            key={provider.id}
            type="button"
            variant="outline"
            className="h-12 w-full justify-center gap-2 rounded-lg shadow-sm"
            disabled={pending !== null}
            onClick={() => void signIn(provider.id)}
          >
            {pending === provider.id ? (
              <Loader2 className="size-4 animate-spin" aria-hidden="true" />
            ) : (
              <NonsOAuthProviderIcon provider={provider.id} className="size-4" />
            )}
            {provider.label}
          </Button>
        ))}
      </div>
      {message ? (
        <p role="alert" className="text-sm text-destructive">
          {message}
        </p>
      ) : null}
    </div>
  )
}

export function NonsLoginCard() {
  const { tokens } = useMotionPolicy()
  return (
    <motion.div
      initial={{ opacity: 0, y: 8 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: tokens.baseMs / 1000 }}
      className="w-full max-w-md"
    >
      <Card className="w-full gap-0 rounded-3xl border border-border bg-card p-0 shadow-2xl ring-0">
        <CardHeader className="p-8 pb-5 sm:p-10 sm:pb-6">
          <CardTitle className="text-[1.75rem] font-bold">登录 Nons</CardTitle>
          <CardDescription className="text-sm">使用第三方账号继续</CardDescription>
        </CardHeader>
        <CardFooter className="flex-col gap-3 bg-transparent px-8 pb-8 pt-2 sm:px-10 sm:pb-10 sm:pt-3">
          <NonsOAuthButtons />
        </CardFooter>
      </Card>
    </motion.div>
  )
}
