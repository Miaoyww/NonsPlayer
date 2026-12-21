import { FloatingChromeSurface } from '@/motion'
import { MusicNavigationItems } from './music-navigation-items'

export function MobileNavigation({ visible = true }: { visible?: boolean }) {
  return (
    <FloatingChromeSurface
      as="nav"
      className="mobile-navigation"
      ariaLabel="音乐导航"
      visible={visible}
      hiddenY={24}
      hiddenScale={0.88}
    >
      <MusicNavigationItems mobile />
    </FloatingChromeSurface>
  )
}
