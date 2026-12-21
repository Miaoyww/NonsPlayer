import { AnimatePresence, motion } from 'motion/react'
import { useMotionPolicy } from '@/motion'
import { usePlayer } from '@/lib/player'
import { useEffect, useState } from 'react'
import { ErrorNoticeViewport } from '@/components/error-notice'
import { NOTICE_DURATION_MS } from '../recovery/error-notices'

export interface PlaybackNoticeMessage {
  id: number
  message: string
}

export function PlaybackNotice({ notice }: { notice?: PlaybackNoticeMessage }) {
  const { mode: motionMode, tokens } = useMotionPolicy()
  const { playbackSource, status, revision } = usePlayer('playbackSource', 'status', 'revision')
  const changed = playbackSource?.changed
    ? status === 'loading'
      ? `正在尝试其它音源 ${playbackSource.displayName} · ${playbackSource.title} — ${playbackSource.artist}`
      : status === 'error'
        ? `备用音源获取失败 ${playbackSource.displayName} · ${playbackSource.title} — ${playbackSource.artist}`
        : undefined
    : undefined
  const [sourceNotice, setSourceNotice] = useState(changed)
  useEffect(() => {
    setSourceNotice(changed)
    if (!changed) return
    const timer = window.setTimeout(() => setSourceNotice(undefined), NOTICE_DURATION_MS)
    return () => window.clearTimeout(timer)
  }, [changed, revision, status])
  const transition = tokens.noticeTransition
  return (
    <div
      data-playback-notices
      className="playback-notice-slot"
      role="status"
      aria-live="polite"
      aria-atomic="true"
    >
      <AnimatePresence mode="popLayout" initial={false}>
        {notice && (
          <motion.p
            key={notice.id}
            layout={motionMode !== 'off' ? 'position' : false}
            className="playback-notice glass-surface"
            initial={motionMode === 'off' ? false : { opacity: 0, y: 12, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={motionMode === 'off' ? undefined : { opacity: 0, y: 8, scale: 0.96 }}
            transition={transition}
          >
            {notice.message}
          </motion.p>
        )}
      </AnimatePresence>
      <ErrorNoticeViewport />
      <AnimatePresence mode="popLayout" initial={false}>
        {sourceNotice && (
          <motion.p
            key={`${revision}:${sourceNotice}`}
            layout={motionMode !== 'off' ? 'position' : false}
            className="playback-notice playback-source-notice glass-surface line-clamp-2"
            title={sourceNotice}
            initial={motionMode === 'off' ? false : { opacity: 0, y: 12, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={motionMode === 'off' ? undefined : { opacity: 0, y: 8, scale: 0.96 }}
            transition={transition}
          >
            {sourceNotice}
          </motion.p>
        )}
      </AnimatePresence>
    </div>
  )
}
