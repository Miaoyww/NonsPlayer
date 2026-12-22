import { OVERLAY_PRIORITY, useOverlayLayer } from '@/motion'
import { useEffect, useState } from 'react'
import { isAndroid } from '@/lib/platform'

export function useMobileLyricsPage(present: boolean) {
  const mobile = isAndroid()
  const [lyricsPage, setLyricsPage] = useState(false)
  useEffect(() => {
    if (!present) setLyricsPage(false)
  }, [present])
  useOverlayLayer({
    id: 'mobile-lyrics-page',
    active: mobile && lyricsPage && present,
    priority: OVERLAY_PRIORITY.sheetPanel,
    onDismiss: () => setLyricsPage(false)
  })
  return {
    mobile,
    lyricsPage,
    showLyricsPage: () => setLyricsPage(true),
    showOverview: () => setLyricsPage(false)
  }
}
