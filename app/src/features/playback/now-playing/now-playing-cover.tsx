import { useCoverImageSource } from '@/components/music/use-cover-source'
import type { CoverPriority } from '@/components/music/cover-queue'
import { Skeleton } from '@/components/ui/skeleton'
import type { CoverInput, CoverSize } from '@/features/music/cover-image'
import { useMotionPolicy } from '@/motion'
import { Music2 } from 'lucide-react'
import { useEffect, useRef, useState } from 'react'

interface CoverLayer {
  id: number
  src: string
}

export function NowPlayingCover({
  cover,
  className = '',
  size = 'normal',
  priority = 'normal'
}: {
  cover?: CoverInput
  className?: string
  size?: CoverSize
  priority?: CoverPriority
}) {
  const { mode } = useMotionPolicy()
  const reduced = mode === 'off'
  const { source, onError, pending } = useCoverImageSource(cover, true, size, priority)
  const [displayed, setDisplayed] = useState<CoverLayer>()
  const [incoming, setIncoming] = useState<CoverLayer>()
  const [incomingReady, setIncomingReady] = useState(false)
  const nextId = useRef(0)
  const missing = !source && !pending
  useEffect(() => {
    if (missing) {
      setDisplayed(undefined)
      setIncoming(undefined)
      setIncomingReady(false)
      return
    }
    if (!source) return
    if (displayed?.src === source || incoming?.src === source) return
    setIncoming({ id: ++nextId.current, src: source })
    setIncomingReady(false)
  }, [missing, source, displayed?.src, incoming?.src])
  const commit = (layer: CoverLayer) => {
    if (incoming?.id !== layer.id) return
    setDisplayed(layer)
    setIncoming(undefined)
    setIncomingReady(false)
  }
  const handleIncomingLoad = (layer: CoverLayer) => {
    if (incoming?.id !== layer.id) return
    if (reduced) {
      setDisplayed(layer)
      setIncoming(undefined)
      setIncomingReady(false)
      return
    }
    setIncomingReady(true)
  }
  return (
    <div
      className={`relative flex shrink-0 items-center justify-center overflow-hidden rounded-lg bg-muted ${className}`}
    >
      {displayed && (
        <img
          key={displayed.id}
          src={displayed.src}
          alt=""
          draggable={false}
          className="absolute inset-0 h-full w-full object-cover"
        />
      )}
      {incoming && (
        <img
          key={incoming.id}
          src={incoming.src}
          alt=""
          draggable={false}
          data-ready={incomingReady ? 'true' : undefined}
          className="now-playing-cover-incoming absolute inset-0 h-full w-full object-cover"
          onLoad={() => handleIncomingLoad(incoming)}
          onError={onError}
          onTransitionEnd={(event) => {
            if (event.target !== event.currentTarget) return
            if (event.propertyName !== 'opacity') return
            commit(incoming)
          }}
        />
      )}
      {!displayed && !incoming && (pending || !!source) && (
        <Skeleton className="music-cover-skeleton pointer-events-none absolute inset-0 rounded-[inherit]" />
      )}
      {missing && !displayed && (
        <Music2 className="size-5 text-muted-foreground" aria-hidden="true" />
      )}
    </div>
  )
}
