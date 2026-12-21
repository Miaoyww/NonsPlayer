import { reportCaughtError } from '@/lib/diagnostics'
import type { BackgroundRender, MeshGradientRenderer } from '@applemusic-like-lyrics/core'
import { useEffect, useRef, useState } from 'react'
import { useMotionPolicy } from '@/motion'
import { useCoverImageSource } from '@/components/music/use-cover-source'
import { useLyricsSettings } from '@/features/lyrics/use-lyrics-settings'
import { isAndroid } from '@/lib/platform'

export function AlbumBackground({
  cover,
  playing,
  hasLyrics,
  active = true,
  enabled = true,
  retainWhenInactive = false
}: {
  cover?: import('@/features/music/types').CoverInput
  playing: boolean
  hasLyrics: boolean
  active?: boolean
  enabled?: boolean
  retainWhenInactive?: boolean
}) {
  const host = useRef<HTMLDivElement>(null)
  const imageRef = useRef<HTMLImageElement>(null)
  const renderer = useRef<BackgroundRender<MeshGradientRenderer> | null>(null)
  const activeRef = useRef(active)
  activeRef.current = active
  const { mode } = useMotionPolicy()
  const reduced = mode === 'off'
  const { backgroundSpeed } = useLyricsSettings()
  const [visible, setVisible] = useState(document.visibilityState !== 'hidden')
  const [ready, setReady] = useState(false)
  const [loadedImage, setLoadedImage] = useState<HTMLImageElement>()
  const retainedCover = useRef(cover)
  if (active) retainedCover.current = cover
  const available = visible && enabled && (active || retainWhenInactive)
  const { source: album, onError } = useCoverImageSource(
    retainWhenInactive && !active ? retainedCover.current : cover,
    available,
    'small'
  )
  const albumImage =
    loadedImage === imageRef.current && loadedImage?.getAttribute('src') === album
      ? loadedImage
      : undefined
  useEffect(() => {
    setLoadedImage((image) => (image?.getAttribute('src') === album ? image : undefined))
  }, [album])
  useEffect(() => {
    const changed = () => setVisible(document.visibilityState !== 'hidden')
    document.addEventListener('visibilitychange', changed)
    return () => document.removeEventListener('visibilitychange', changed)
  }, [])
  useEffect(() => {
    setReady(false)
    if (!host.current || !albumImage || !available) return
    let disposed = false
    let background: BackgroundRender<MeshGradientRenderer> | undefined
    // Keep shader compilation and canvas creation out of the slide-in animation.
    void import('@applemusic-like-lyrics/core')
      .then(async ({ BackgroundRender, MeshGradientRenderer }) => {
        if (disposed || !host.current || (!activeRef.current && !retainWhenInactive)) return
        background = BackgroundRender.new(MeshGradientRenderer)
        background.pause()
        background.setFPS(isAndroid() ? 24 : 30)
        background.setRenderScale(isAndroid() ? 0.35 : 0.5)
        const element = background.getElement()
        element.style.cssText = 'position:absolute;inset:0;width:100%;height:100%;display:block;'
        host.current.appendChild(element)
        renderer.current = background
        // Reuse the successfully loaded fallback image, so AMLL does not fetch/retry separately.
        await background.setAlbum(albumImage)
        if (!disposed) setReady(true)
      })
      .catch((cause) => {
        reportCaughtError('app/src/features/lyrics/album-background.tsx', cause)

        if (disposed) return
        background?.dispose()
        background = undefined
        renderer.current = null
      })
    return () => {
      disposed = true
      background?.dispose()
      renderer.current = null
    }
  }, [albumImage, available, retainWhenInactive])
  useEffect(() => {
    const background = renderer.current
    if (!background) return
    background.setFlowSpeed(backgroundSpeed)
    background.setHasLyric(hasLyrics)
    background.setStaticMode(!!reduced)
    if (active && visible && playing && !reduced) background.resume()
    else background.pause()
  }, [album, visible, active, ready, playing, reduced, hasLyrics, backgroundSpeed])
  return (
    <div
      className="album-background pointer-events-none absolute inset-0 overflow-hidden"
      aria-hidden="true"
    >
      {album && (
        // AMLL 会把这张图绘入 canvas 取色；资源协议返回本窗口 Origin 的 CORS 头，
        // 以匿名跨域方式加载可避免画布被污染而取色失败。
        <img
          key={album}
          ref={imageRef}
          src={album}
          crossOrigin="anonymous"
          alt=""
          onLoad={(event) => {
            if (event.currentTarget === imageRef.current) setLoadedImage(event.currentTarget)
          }}
          onError={(event) => {
            if (event.currentTarget !== imageRef.current) return
            setLoadedImage(undefined)
            onError()
          }}
          className={
            ready
              ? 'absolute size-full object-cover opacity-0'
              : 'absolute size-full scale-125 object-cover opacity-70 blur-2xl'
          }
          style={ready ? { visibility: 'hidden' } : undefined}
        />
      )}
      <div ref={host} className="album-background-canvas absolute inset-0" data-ready={ready} />
      <div className="album-background-scrim absolute inset-0" />
    </div>
  )
}
