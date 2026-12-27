import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { DesktopLyricsApp } from '@/features/desktop-lyrics/desktop-lyrics-app'
import '@/features/desktop-lyrics/desktop-lyrics.css'
import { initializeFontSettings } from '@/features/settings/appearance/font-settings'
import { mountWithSettings } from '@/lib/settings-store'
import { installDiagnostics } from '@/lib/diagnostics'

document.documentElement.style.background = 'transparent'
document.body.style.background = 'transparent'
document.documentElement.dataset.desktopLyrics = 'true'
installDiagnostics()

window.addEventListener('contextmenu', (event) => {
  event.preventDefault()
})

const root = createRoot(document.getElementById('root') as HTMLElement)
mountWithSettings(() => {
  initializeFontSettings()
  root.render(
    <StrictMode>
      <DesktopLyricsApp />
    </StrictMode>
  )
})
