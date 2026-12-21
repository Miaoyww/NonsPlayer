'use client'

import type { CSSProperties, SVGProps } from 'react'
import type { Variants } from 'motion/react'
import { cn } from '@/lib/utils'

type AudioLinesProps = Omit<SVGProps<SVGSVGElement>, 'animate'> & {
  size?: number
  animate?: boolean | string
}

const animations = {
  default: {} as Record<string, Variants>
} as const

const BARS = [
  { x: 2, y1: 10, y2: 13, min: 1, max: 3, duration: '1.15s', delay: '0s' },
  { x: 6, y1: 6, y2: 17, min: 0.45, max: 1.45, duration: '1.3s', delay: '-0.35s' },
  { x: 10, y1: 3, y2: 21, min: 0.45, max: 1.05, duration: '1.05s', delay: '-0.7s' },
  { x: 14, y1: 8, y2: 15, min: 0.65, max: 2, duration: '1.25s', delay: '-0.2s' },
  { x: 18, y1: 5, y2: 18, min: 0.4, max: 1.2, duration: '1.1s', delay: '-0.55s' },
  { x: 22, y1: 10, y2: 13, min: 1, max: 2.6, duration: '1.2s', delay: '-0.4s' }
] as const

function AudioLines({ size = 24, animate = false, className, ...props }: AudioLinesProps) {
  const active = Boolean(animate) && animate !== 'false'

  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={2}
      strokeLinecap="round"
      strokeLinejoin="round"
      className={cn('audio-lines-icon', className)}
      data-animate={active ? 'true' : 'false'}
      {...props}
    >
      {BARS.map((bar) => (
        <line
          key={bar.x}
          x1={bar.x}
          y1={bar.y1}
          x2={bar.x}
          y2={bar.y2}
          className="audio-lines-bar"
          style={
            {
              '--bar-min': String(bar.min),
              '--bar-max': String(bar.max),
              animationDuration: bar.duration,
              animationDelay: bar.delay
            } as CSSProperties
          }
        />
      ))}
    </svg>
  )
}

export {
  animations,
  AudioLines,
  AudioLines as AudioLinesIcon,
  type AudioLinesProps,
  type AudioLinesProps as AudioLinesIconProps
}
