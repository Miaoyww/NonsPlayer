import { UserRound } from 'lucide-react'
import { useNonsAccount } from './nons-account-store'
import { NonsOAuthProviderIcon } from './nons-oauth-provider'

export function NonsAccountCard({ onClick }: { onClick: () => void }) {
  const { status, user } = useNonsAccount()
  const account = status === 'authenticated' ? user : undefined
  return (
    <button type="button" className="nons-account-card" onClick={onClick}>
      <span className="nons-account-avatar">
        {account?.avatar ? <img src={account.avatar} alt="" /> : <UserRound aria-hidden="true" />}
      </span>
      <span className="min-w-0 flex-1">
        <span className="block truncate text-sm font-semibold leading-5 tracking-tight">
          {account?.displayName ?? '登录你的 Nons'}
        </span>
        {account ? (
          <span className="nons-account-meta">
            <NonsOAuthProviderIcon provider={account.provider} />
            {account.provider === 'google' ? 'Google' : 'Github'}
          </span>
        ) : (
          <span className="nons-account-meta">同步歌单以及播放数据</span>
        )}
      </span>
    </button>
  )
}
