import { FloatingChromeSurface } from '@/motion'
import { useAndroidViewportState } from '@/lib/android-viewport'
import { MusicNavigationItems } from './music-navigation-items'

export function MobileNavigation({ visible = true }: { visible?: boolean }) {
  const { orientation, keyboardOpen, landscapeCompact } = useAndroidViewportState()
  const railMode = orientation === 'landscape' && landscapeCompact
  return (
    <FloatingChromeSurface
      as="nav"
      className="mobile-navigation"
      ariaLabel="音乐导航"
      visible={visible && !keyboardOpen}
      centerY={railMode}
      hiddenX={railMode ? -24 : 0}
      hiddenY={railMode ? 0 : 24}
      hiddenScale={0.88}
      dataSwipeIgnore={railMode}
    >
      <MusicNavigationItems mobile />
    </FloatingChromeSurface>
  )
}
