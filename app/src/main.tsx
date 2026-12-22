import React from 'react'
import ReactDOM from 'react-dom/client'
import App from './App'
import '@/styles/globals.css'
import { initializeFontSettings } from '@/features/settings/appearance/font-settings'
import { initializeGlassEffect } from '@/features/settings/appearance/use-glass-effect'
import { installPluginBridge } from '@/plugins/host'
import { isAndroid } from '@/lib/platform'
import { installDiagnostics } from '@/lib/diagnostics'
import PluginWindowHost, { isPluginWindow } from '@/plugins/window-host'

if (isAndroid()) document.documentElement.dataset.platform = 'android'

installDiagnostics()
initializeFontSettings()
initializeGlassEffect()
installPluginBridge()
const pluginWindow = isPluginWindow()
if (pluginWindow) {
  document.documentElement.dataset.pluginWindow = 'true'
  document.documentElement.style.background = 'transparent'
  document.body.style.background = 'transparent'
}

// Release WebViews are application surfaces, not browser windows.
if (!import.meta.env.DEV) {
  window.addEventListener(
    'keydown',
    (event) => {
      const key = event.key.toLowerCase()
      const command = event.ctrlKey || event.metaKey
      const browserShortcut =
        key === 'f12' ||
        key === 'f5' ||
        (command &&
          !event.altKey &&
          ['f', 'g', 'p', 'r', 's', 'u', '+', '=', '-', '0'].includes(key)) ||
        (command && (event.shiftKey || event.altKey) && ['i', 'j', 'c'].includes(key))
      if (!browserShortcut) return
      event.preventDefault()
      // Ctrl/Cmd+F is handled by the workspace list finder in both dev and release.
      if (command && key === 'f' && !event.altKey && !event.shiftKey) return
      event.stopImmediatePropagation()
    },
    { capture: true }
  )
}

// Let custom menus handle the event first, then suppress the WebView default menu.
// Text fields keep the native menu so long-press can still paste and select.
// Kept free of TS-only syntax: the release-shortcut test evaluates this region as plain JS.
window.addEventListener('contextmenu', (event) => {
  const target = event.target
  const closest = target && 'closest' in target ? target.closest : undefined
  if (
    typeof closest === 'function' &&
    closest.call(
      target,
      'input, textarea, [contenteditable]:not([contenteditable="false"]), [role="textbox"]'
    )
  )
    return
  event.preventDefault()
})

// Keep Tab from moving focus or triggering component-level navigation.
window.addEventListener(
  'keydown',
  (event) => {
    if (event.key !== 'Tab') return
    event.preventDefault()
    event.stopImmediatePropagation()
  },
  { capture: true }
)

ReactDOM.createRoot(document.getElementById('root') as HTMLElement).render(
  <React.StrictMode>{pluginWindow ? <PluginWindowHost /> : <App />}</React.StrictMode>
)
