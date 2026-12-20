import { UserRound } from 'lucide-react'

type NonsAccountProvider = 'google' | 'github'

type NonsAccount = {
  displayName: string
  avatar?: string
  provider: NonsAccountProvider
}

function ProviderIcon({ provider }: { provider: NonsAccountProvider }) {
  if (provider === 'github') {
    return (
      <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <path d="M12 0c6.63 0 12 5.276 12 11.79-.001 5.067-3.29 9.567-8.175 11.187-.6.118-.825-.25-.825-.56 0-.398.015-1.665.015-3.242 0-1.105-.375-1.813-.81-2.181 2.67-.295 5.475-1.297 5.475-5.822 0-1.297-.465-2.344-1.23-3.169.12-.295.54-1.503-.12-3.125 0 0-1.005-.324-3.3 1.209a11.32 11.32 0 00-3-.398c-1.02 0-2.04.133-3 .398-2.295-1.518-3.3-1.209-3.3-1.209-.66 1.622-.24 2.83-.12 3.125-.765.825-1.23 1.887-1.23 3.169 0 4.51 2.79 5.527 5.46 5.822-.345.294-.66.81-.765 1.577-.69.31-2.415.81-3.495-.973-.225-.354-.9-1.223-1.845-1.209-1.005.015-.405.56.015.781.51.28 1.095 1.327 1.23 1.666.24.663 1.02 1.93 4.035 1.385 0 .988.015 1.916.015 2.196 0 .31-.225.664-.825.56C3.303 21.374-.003 16.867 0 11.791 0 5.276 5.37 0 12 0z" />
      </svg>
    )
  }
  return (
    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path d="M21.35 11.1h-9.17v2.98h5.27c-.23 1.54-1.69 4.51-5.27 4.51-3.17 0-5.75-2.62-5.75-5.85s2.58-5.85 5.75-5.85c1.81 0 3.02.77 3.71 1.43l2.53-2.44C16.83 4.2 14.75 3.3 12.18 3.3 7.07 3.3 3 7.37 3 12.48s4.07 9.18 9.18 9.18c5.3 0 8.82-3.72 8.82-8.97 0-.6-.06-1.07-.15-1.59z" />
    </svg>
  )
}

export function NonsAccountCard({
  account,
  onClick
}: {
  account?: NonsAccount
  onClick: () => void
}) {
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
            <ProviderIcon provider={account.provider} />
            {account.provider === 'google' ? 'Google' : 'GitHub'}
          </span>
        ) : (
          <span className="nons-account-meta">同步歌单以及播放数据</span>
        )}
      </span>
    </button>
  )
}
