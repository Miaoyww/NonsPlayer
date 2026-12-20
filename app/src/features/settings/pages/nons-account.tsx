import { NonsLoginCard } from '@/features/account/nons-login-card'
import { useNonsAccount } from '@/features/account/nons-account-store'

export function NonsAccountPage() {
  const { status } = useNonsAccount()
  if (status !== 'anonymous') return null
  return (
    <div className="nons-account-page">
      <NonsLoginCard />
    </div>
  )
}
