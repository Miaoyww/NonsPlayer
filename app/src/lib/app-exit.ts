import { exit } from '@tauri-apps/api/app'
import { reportCaughtError } from '@/lib/diagnostics'

// Zipping through tabs and pages must not quit the app by accident, so the root
// page follows the Android convention of asking for a second press within 2s.
const CONFIRM_WINDOW_MS = 2000
let armedAt = 0

export const exitConfirmMessage = '再按一次返回键退出'

/**
 * Returns a message when the press only arms the exit, or `undefined` after the
 * app was asked to exit. Repeat presses past the window re-arm the timer.
 */
export async function requestAppExit(): Promise<string | undefined> {
  const now = Date.now()
  if (now - armedAt > CONFIRM_WINDOW_MS) {
    armedAt = now
    return exitConfirmMessage
  }
  armedAt = 0
  try {
    await exit(0)
  } catch (cause) {
    reportCaughtError('app/src/lib/app-exit.ts', cause)
    // The exit permission may be missing; surface a message rather than a dead press.
    return '无法退出应用，请从系统最近任务中关闭'
  }
  return undefined
}

/** Test seam: forget any armed confirmation. */
export function resetExitConfirmation() {
  armedAt = 0
}
