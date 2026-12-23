import { OVERLAY_PRIORITY, useOverlayLayer } from '@/motion'
import { useEffect, useState } from 'react'
import { isAndroid } from '@/lib/platform'

export type MobileFullscreenPage = 'overview' | 'lyrics' | 'information'

export function useMobileLyricsPage(present: boolean) {
  const mobile = isAndroid()
  const [page, setPage] = useState<MobileFullscreenPage>('overview')
  useEffect(() => {
    if (!present) setPage('overview')
  }, [present])
  useOverlayLayer({
    id: 'mobile-lyrics-page',
    active: mobile && page !== 'overview' && present,
    priority: OVERLAY_PRIORITY.sheetPanel,
    onDismiss: () => setPage(page === 'information' ? 'lyrics' : 'overview')
  })
  return {
    mobile,
    page,
    lyricsPage: page === 'lyrics',
    informationPage: page === 'information',
    showPage: setPage,
    showLyricsPage: () => setPage('lyrics'),
    showInformationPage: () => setPage('information'),
    showOverview: () => setPage('overview')
  }
}
