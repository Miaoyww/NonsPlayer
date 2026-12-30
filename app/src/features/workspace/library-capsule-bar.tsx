import { motion } from 'motion/react'
import { GalleryHorizontal, LayoutGrid } from 'lucide-react'
import { useLibraryViewState } from '@/features/library/music-library/library-view-state'
import type { LibraryTab } from '@/features/library/shared/library-api'
import { cn } from '@/lib/utils'
import { useMotionPolicy } from '@/motion'

const CAPSULE_TABS: readonly { value: LibraryTab; label: string }[] = [
  { value: 'playlist', label: '歌单' },
  { value: 'album', label: '专辑' },
  { value: 'artist', label: '艺人' },
  { value: 'history', label: '听歌记录' }
]

export function LibraryCapsuleBar() {
  const { tab, setTab, viewMode, toggleViewMode, readOnly } = useLibraryViewState()
  const { mode: motionMode } = useMotionPolicy()
  const reducedMotion = motionMode === 'off'
  const visibleTabs = CAPSULE_TABS.filter((item) => !readOnly || item.value !== 'history')
  const showViewToggle = tab === 'playlist'

  return (
    <nav aria-label="音乐库分类" className="library-capsule glass-surface">
      <div className="library-capsule-tabs">
        {visibleTabs.map((item) => {
          const active = tab === item.value
          return (
            <button
              key={item.value}
              type="button"
              aria-pressed={active}
              onClick={() => setTab(item.value)}
              className={cn('library-capsule-tab', active && 'is-active')}
            >
              {active && (
                <motion.span
                  layoutId="library-capsule-active-pill"
                  aria-hidden="true"
                  className="library-capsule-pill"
                  transition={
                    reducedMotion
                      ? { duration: 0 }
                      : { type: 'spring', stiffness: 460, damping: 36, mass: 0.7 }
                  }
                />
              )}
              <span className="relative z-[1]">{item.label}</span>
            </button>
          )
        })}
      </div>
      {showViewToggle && (
        <button
          type="button"
          className="library-capsule-toggle"
          aria-label={viewMode === 'carousel' ? '切换到网格视图' : '切换到轮播视图'}
          title={viewMode === 'carousel' ? '网格视图' : '轮播视图'}
          aria-pressed={viewMode === 'grid'}
          onClick={toggleViewMode}
        >
          {viewMode === 'carousel' ? (
            <LayoutGrid className="size-4" aria-hidden="true" />
          ) : (
            <GalleryHorizontal className="size-4" aria-hidden="true" />
          )}
        </button>
      )}
    </nav>
  )
}
