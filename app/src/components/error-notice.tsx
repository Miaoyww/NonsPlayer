import { AnimatePresence, motion } from 'motion/react'
import { useMotionPolicy } from '@/motion'
import { reportCaughtError } from '@/lib/diagnostics'
import { useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react'
import { errorNotices } from '@/features/playback/recovery/error-notices'

function hasVisiblePlayback() {
  return [...document.querySelectorAll('[data-playback-notices]')].some((slot) => {
    for (let element: Element | null = slot; element; element = element.parentElement) {
      const style = window.getComputedStyle(element)
      if (
        element.hasAttribute('hidden') ||
        element.getAttribute('aria-hidden') === 'true' ||
        style.display === 'none' ||
        style.visibility === 'hidden'
      )
        return false
    }
    return true
  })
}

/** Dialogs own their errors. Other pages use a mounted playback notice slot. */
export function ErrorNotice({ error: message }: { error?: string | null }) {
  const error = message === '账号或音乐来源状态已变化，请重试' ? undefined : message
  const anchor = useRef<HTMLSpanElement>(null)
  const [inline, setInline] = useState(false)
  useLayoutEffect(() => {
    if (!error) return
    const local = !!anchor.current?.closest('[role="dialog"], [role="alertdialog"]')
    const playback = !local && hasVisiblePlayback()
    setInline(local || !playback)
    if (!local && playback) errorNotices.push(error)
  }, [error])
  return (
    <>
      <span ref={anchor} hidden />
      {error && inline && (
        <p role="alert" className="whitespace-pre-line break-words text-sm text-destructive">
          {error}
        </p>
      )}
    </>
  )
}

/** Render in the existing bar or full-screen slot, inheriting its placement. */
export function ErrorNoticeViewport() {
  const { mode: motionMode, tokens } = useMotionPolicy()
  const messages = useSyncExternalStore(errorNotices.subscribe, errorNotices.getSnapshot)
  const transition = tokens.noticeTransition
  return (
    <AnimatePresence mode="popLayout" initial={false}>
      {messages.map((item) => (
        <motion.div
          key={item.id}
          layout={motionMode !== 'off' ? 'position' : false}
          role="alert"
          className="playback-notice glass-surface"
          data-actionable={!!item.actions?.length}
          initial={motionMode === 'off' ? false : { opacity: 0, y: 12, scale: 0.96 }}
          animate={{ opacity: 1, y: 0, scale: 1 }}
          exit={motionMode === 'off' ? undefined : { opacity: 0, y: 8, scale: 0.96 }}
          transition={transition}
        >
          <p>{item.message}</p>
          {item.actions?.length ? (
            <div className="mt-2 flex flex-wrap items-center gap-3">
              {item.actions.map((action) => (
                <button
                  key={action.label}
                  type="button"
                  className="text-xs font-medium underline underline-offset-4"
                  onClick={() => {
                    errorNotices.dismiss(item.id)
                    void Promise.resolve()
                      .then(action.run)
                      .catch((cause) => {
                        reportCaughtError('errorNotice.action', cause)
                        errorNotices.push(cause instanceof Error ? cause.message : String(cause))
                      })
                  }}
                >
                  {action.label}
                </button>
              ))}
              <button
                type="button"
                className="ml-auto text-xs opacity-70"
                aria-label="关闭错误提示"
                onClick={() => errorNotices.dismiss(item.id)}
              >
                关闭
              </button>
            </div>
          ) : null}
        </motion.div>
      ))}
    </AnimatePresence>
  )
}
