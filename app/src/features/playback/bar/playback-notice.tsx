import { usePlayer } from '@/lib/player'
import { useEffect, useState, useSyncExternalStore } from 'react'
import { ErrorNoticeViewport } from '@/components/error-notice'
import { errorNotices, NOTICE_DURATION_MS } from '../recovery/error-notices'

export interface PlaybackNoticeMessage {
  id: number
  message: string
}

export function PlaybackNotice({ notice }: { notice?: PlaybackNoticeMessage }) {
  const { playbackSource, status, revision } = usePlayer('playbackSource', 'status', 'revision')
  const errors = useSyncExternalStore(errorNotices.subscribe, errorNotices.getSnapshot)
  const [dismissed, setDismissed] = useState<number>()
  useEffect(() => {
    if (errors.length && notice) setDismissed(notice.id)
  }, [errors.length, notice])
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
  return (
    <div
      data-playback-notices
      className="playback-notice-slot"
      role="status"
      aria-live="polite"
      aria-atomic="true"
    >
      {notice && notice.id !== dismissed && !errors.length && (
        <p key={notice.id} className="playback-notice glass-surface">
          {notice.message}
        </p>
      )}
      <ErrorNoticeViewport />
      {sourceNotice && (
        <p
          key={`${revision}:${sourceNotice}`}
          className="playback-notice playback-source-notice glass-surface line-clamp-2"
          title={sourceNotice}
        >
          {sourceNotice}
        </p>
      )}
    </div>
  )
}
