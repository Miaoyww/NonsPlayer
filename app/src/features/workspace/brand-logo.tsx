import { cn } from '@/lib/utils'

/**
 * 几何源自 `app/src/assets/logo-dark-cobalt.svg`，去掉底框后外侧两根竖条随 `currentColor` 自适应明暗主题与页面前景色，
 * 内侧两根保持品牌钴蓝。
 */
export function BrandLogo({ className }: { className?: string }) {
  return (
    <svg
      viewBox="104 104 304 304"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      className={cn('shrink-0 text-foreground', className)}
      aria-hidden="true"
    >
      <rect x="125" y="130" width="46" height="252" rx="23" fill="currentColor" />
      <rect x="197" y="156" width="46" height="134" rx="23" fill="#245DF1" />
      <rect x="269" y="222" width="46" height="134" rx="23" fill="#245DF1" />
      <rect x="341" y="130" width="46" height="252" rx="23" fill="currentColor" />
    </svg>
  )
}
