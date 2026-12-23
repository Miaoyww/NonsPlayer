import { cn } from 'cn'

export interface DotNavItem {
  key: string
  label: string
  ariaLabel?: string
  disabled?: boolean
}

export function DotNav({
  items,
  activeIndex,
  onSelect,
  ariaLabel,
  className,
  compact = false,
  current = 'page'
}: {
  items: DotNavItem[]
  activeIndex: number
  onSelect: (index: number) => void
  ariaLabel: string
  className?: string
  compact?: boolean
  current?: 'page' | 'step'
}) {
  return (
    <nav className={cn('dot-nav', compact && 'dot-nav-compact', className)} aria-label={ariaLabel}>
      {items.map((item, index) => {
        const active = index === activeIndex
        return (
          <button
            key={item.key}
            type="button"
            className={cn('dot-nav-item', active && 'is-active')}
            aria-label={item.ariaLabel ?? item.label}
            aria-current={active ? current : undefined}
            disabled={item.disabled}
            onClick={() => onSelect(index)}
          >
            <span className="dot-nav-marker" aria-hidden="true" />
          </button>
        )
      })}
    </nav>
  )
}
