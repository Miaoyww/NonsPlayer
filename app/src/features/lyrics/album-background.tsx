import { reportCaughtError } from '@/lib/diagnostics'
import type { BackgroundRender, BaseRenderer } from '@applemusic-like-lyrics/core'
import { useCallback, useEffect, useRef, useState } from 'react'
import { useMotionPolicy } from '@/motion'
import { useCoverImageSource } from '@/components/music/use-cover-source'
import { useLyricsSettings } from '@/features/lyrics/use-lyrics-settings'
import { isAndroid } from '@/lib/platform'

interface CoverTarget {
  src: string
  image: HTMLImageElement
}

interface PreviewLayer {
  id: number
  src: string
}

export function AlbumBackground({
  cover,
  hasLyrics,
  active = true,
  enabled = true,
  retainWhenInactive = false
}: {
  cover?: import('@/features/music/types').CoverInput
  hasLyrics: boolean
  active?: boolean
  enabled?: boolean
  retainWhenInactive?: boolean
}) {
  const host = useRef<HTMLDivElement>(null)
  const imageRef = useRef<HTMLImageElement>(null)
  const renderer = useRef<BackgroundRender<BaseRenderer> | null>(null)
  const target = useRef<CoverTarget | null | undefined>(undefined)
  const applied = useRef<CoverTarget | null | undefined>(undefined)
  const importing = useRef(false)
  const albumToken = useRef(0)
  const layerId = useRef(0)
  const { mode } = useMotionPolicy()
  const reduced = mode === 'off'
  const { backgroundSpeed, backgroundRenderer, staticBackground } = useLyricsSettings()
  const [visible, setVisible] = useState(document.visibilityState !== 'hidden')
  const [ready, setReady] = useState(false)
  const [hasTarget, setHasTarget] = useState(false)
  const [layers, setLayers] = useState<PreviewLayer[]>([])
  const [rendererAttempt, setRendererAttempt] = useState(0)
  const availableRef = useRef(false)
  const retainedCover = useRef(cover)
  if (active) retainedCover.current = cover
  const available = visible && enabled && (active || retainWhenInactive)
  availableRef.current = available
  const {
    source: album,
    onError,
    pending
  } = useCoverImageSource(
    retainWhenInactive && !active ? retainedCover.current : cover,
    available,
    'small'
  )
  const missing = available && !album && !pending
  useEffect(() => {
    const changed = () => setVisible(document.visibilityState !== 'hidden')
    document.addEventListener('visibilitychange', changed)
    return () => document.removeEventListener('visibilitychange', changed)
  }, [])
  useEffect(() => {
    if (available) return
    target.current = undefined
    applied.current = undefined
    setHasTarget(false)
    setReady(false)
    setLayers([])
  }, [available])
  useEffect(() => {
    if (!missing) return
    target.current = null
    setHasTarget(false)
    setLayers([])
  }, [missing])
  const syncAlbum = useCallback(() => {
    const background = renderer.current
    if (!background) return
    const next = target.current
    if (!next || next === applied.current) return
    applied.current = next
    const token = ++albumToken.current
    void background.setAlbum(next.image).then(
      () => {
        if (renderer.current !== background || albumToken.current !== token) return
        setReady(true)
      },
      (cause) => {
        reportCaughtError('app/src/features/lyrics/album-background.tsx', cause)
        if (renderer.current !== background || albumToken.current !== token) return
        albumToken.current++
        renderer.current = null
        background.pause()
        background.dispose()
        setReady(false)
      }
    )
  }, [])
  useEffect(() => {
    if (backgroundRenderer === 'blur' || !available || !hasTarget || renderer.current) return
    let disposed = false
    let background: BackgroundRender<BaseRenderer> | undefined
    importing.current = true
    // Keep shader compilation and canvas creation out of the slide-in animation.
    void import('@applemusic-like-lyrics/core')
      .then(
        ({
          BackgroundRender,
          IsolationRenderer,
          MeshGradientRenderer,
          PixiRenderer,
          TitaniumRenderer
        }) => {
          if (disposed) return
          importing.current = false
          if (!host.current || renderer.current) return
          const RendererType: new (canvas: HTMLCanvasElement) => BaseRenderer =
            backgroundRenderer === 'pixi'
              ? PixiRenderer
              : backgroundRenderer === 'isolation'
                ? IsolationRenderer
                : backgroundRenderer === 'titanium'
                  ? TitaniumRenderer
                  : MeshGradientRenderer
          background = BackgroundRender.new(RendererType)
          background.pause()
          background.setFPS(isAndroid() ? 24 : 30)
          background.setRenderScale(isAndroid() ? 0.35 : 0.5)
          const element = background.getElement()
          element.style.cssText = 'position:absolute;inset:0;width:100%;height:100%;display:block;'
          host.current.appendChild(element)
          renderer.current = background
          syncAlbum()
        }
      )
      .catch((cause) => {
        if (disposed) return
        importing.current = false
        reportCaughtError('app/src/features/lyrics/album-background.tsx', cause)

        background?.dispose()
        background = undefined
        renderer.current = null
      })
    return () => {
      disposed = true
      importing.current = false
      const activeRenderer = renderer.current
      renderer.current = null
      activeRenderer?.pause()
      activeRenderer?.dispose()
      applied.current = undefined
      setReady(false)
    }
  }, [available, hasTarget, rendererAttempt, backgroundRenderer, syncAlbum])
  const loadAlbum = (src: string, image: HTMLImageElement) => {
    target.current = { src, image }
    setHasTarget(true)
    setLayers((previous) => {
      if (previous[previous.length - 1]?.src === src) return previous
      const layer = { id: ++layerId.current, src }
      return reduced ? [layer] : [...previous.slice(-1), layer]
    })
    if (renderer.current) syncAlbum()
    else if (!importing.current && availableRef.current && backgroundRenderer !== 'blur')
      setRendererAttempt((value) => value + 1)
  }
  useEffect(() => {
    const background = renderer.current
    if (!background) return
    background.setHasLyric(hasLyrics)
    const still = reduced || staticBackground
    background.setStaticMode(still)
    background.setFlowSpeed(still ? 0 : backgroundSpeed)
    if (active && visible) background.resume()
    else background.pause()
  }, [album, visible, active, ready, reduced, hasLyrics, backgroundSpeed, staticBackground])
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
            const image = event.currentTarget
            if (image === imageRef.current) loadAlbum(album, image)
          }}
          onError={(event) => {
            if (event.currentTarget !== imageRef.current) return
            onError()
          }}
          className="absolute size-full object-cover opacity-0"
        />
      )}
      {layers.length > 0 && (
        <div
          className="album-background-preview"
          data-hidden={ready && backgroundRenderer !== 'blur' ? 'true' : undefined}
        >
          {layers.map((layer, index) => (
            <img
              key={layer.id}
              src={layer.src}
              alt=""
              className="album-background-preview-image"
              data-incoming={index === layers.length - 1 && layers.length > 1 ? 'true' : undefined}
              onAnimationEnd={(event) => {
                if (event.target !== event.currentTarget) return
                if (event.animationName !== 'album-background-preview-in') return
                setLayers((previous) =>
                  previous.length > 1 && previous[previous.length - 1]?.id === layer.id
                    ? [previous[previous.length - 1]]
                    : previous
                )
              }}
            />
          ))}
        </div>
      )}
      <div ref={host} className="album-background-canvas absolute inset-0" data-ready={ready} />
      <div className="album-background-scrim absolute inset-0" />
    </div>
  )
}
