import { FloatingChromeSurface } from '@/motion'
import { useAndroidViewportState } from '@/lib/android-viewport'
import { MusicNavigationItems } from './music-navigation-items'

export function MobileNavigation({ visible = true }: { visible?: boolean }) {
  const { orientation, keyboardOpen } = useAndroidViewportState()
  const landscape = orientation === 'landscape'
  return (
    <FloatingChromeSurface
      as="nav"
      className="mobile-navigation"
      ariaLabel="音乐导航"
      visible={visible && !keyboardOpen}
      hiddenX={landscape ? -24 : 0}
      hiddenY={landscape ? 0 : 24}
      hiddenScale={0.88}
      dataSwipeIgnore={landscape}
    >
      <MusicNavigationItems mobile />
    </FloatingChromeSurface>
  )
}
