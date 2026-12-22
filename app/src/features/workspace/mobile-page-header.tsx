import { ChevronLeft, Search, X } from 'lucide-react'
import { AnimatePresence, motion } from 'motion/react'
import { MOTION_EASE, useMotionPolicy } from '@/motion'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'

export function MobilePageHeader({
  title,
  description,
  onBack,
  search
}: {
  title: string
  description?: string
  onBack: () => void
  search?: {
    open: boolean
    query: string
    onOpen: () => void
    onClose: () => void
    onChange: (value: string) => void
  }
}) {
  const { mode, tokens } = useMotionPolicy()
  return (
    <header className="mobile-page-header">
      <AnimatePresence initial={false} mode="wait">
        {search?.open ? (
          <motion.div
            key="search"
            className="mobile-collection-search-row"
            initial={mode === 'off' ? false : { opacity: 0, x: 16 }}
            animate={{ opacity: 1, x: 0 }}
            exit={mode === 'off' ? undefined : { opacity: 0, x: 12 }}
            transition={{ duration: tokens.baseMs / 1000, ease: MOTION_EASE.push }}
          >
            <div className="mobile-collection-search-field">
              <Search className="size-5 shrink-0 text-muted-foreground" aria-hidden="true" />
              <Input
                autoFocus
                type="text"
                inputMode="search"
                enterKeyHint="search"
                aria-label="搜索列表歌曲"
                placeholder="搜索歌单内歌曲"
                maxLength={85}
                value={search.query}
                className="min-w-0 border-0 bg-transparent shadow-none focus-visible:border-transparent focus-visible:ring-0"
                onChange={(event) => search.onChange(event.target.value)}
                onKeyDown={(event) => {
                  if (event.key === 'Escape') search.onClose()
                  if (event.key === 'Enter') event.currentTarget.blur()
                }}
              />
              {search.query && (
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="清空列表搜索"
                  onClick={() => search.onChange('')}
                >
                  <X aria-hidden="true" />
                </Button>
              )}
            </div>
            <Button variant="ghost" onClick={search.onClose}>
              取消
            </Button>
          </motion.div>
        ) : (
          <motion.div
            key="title"
            className="mobile-page-title-row"
            initial={mode === 'off' ? false : { opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={mode === 'off' ? undefined : { opacity: 0 }}
            transition={{ duration: tokens.fastMs / 1000 }}
          >
            <Button variant="ghost" size="icon-lg" aria-label="返回上一页" onClick={onBack}>
              <ChevronLeft aria-hidden="true" />
            </Button>
            <div className="min-w-0 flex-1">
              <h1 className="truncate text-lg font-bold">{title}</h1>
              {description && <p className="text-sm text-muted-foreground">{description}</p>}
            </div>
            {search && (
              <Button
                variant="ghost"
                size="icon-lg"
                aria-label="搜索列表歌曲"
                onClick={search.onOpen}
              >
                <Search aria-hidden="true" />
              </Button>
            )}
          </motion.div>
        )}
      </AnimatePresence>
    </header>
  )
}
