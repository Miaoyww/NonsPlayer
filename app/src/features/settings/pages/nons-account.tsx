import { NonsLoginCard } from '@/features/account/nons-login-card'
import { NonsAccountSettings } from '@/features/account/nons-account-settings'
import { useNonsAccount } from '@/features/account/nons-account-store'

export function NonsAccountPage() {
  const { status } = useNonsAccount()
  if (status === 'loading') return null
  return (
    <div className={`nons-account-page ${status === 'anonymous' ? 'nons-account-login-page' : ''}`}>
      {status === 'authenticated' ? <NonsAccountSettings /> : <NonsLoginCard />}
    </div>
  )
}
