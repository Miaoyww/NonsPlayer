import React from 'react'
import ReactDOM from 'react-dom/client'
import '@/styles/globals.css'
import { initializeFontSettings } from '@/features/settings/appearance/font-settings'
import { mountWithSettings } from '@/lib/settings-store'
import { installPluginBridge } from '@/plugins/host'
import { installDiagnostics } from '@/lib/diagnostics'
import PluginWindowHost from '@/plugins/window-host'

installDiagnostics()
installPluginBridge()
document.documentElement.dataset.pluginWindow = 'true'
document.documentElement.style.background = 'transparent'
document.body.style.background = 'transparent'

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

const root = ReactDOM.createRoot(document.getElementById('root') as HTMLElement)
mountWithSettings(() => {
  initializeFontSettings()
  root.render(
    <React.StrictMode>
      <PluginWindowHost />
    </React.StrictMode>
  )
})
