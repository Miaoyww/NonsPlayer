import { useMotionPolicy, type MotionSpeed } from '@/motion'
import { ToggleGroup, ToggleGroupItem } from '@/components/ui/toggle-group'
import { SettingsCard } from '../shell/settings-card'

const speedOptions: readonly { value: MotionSpeed; label: string }[] = [
  { value: 'slow', label: '慢' },
  { value: 'medium', label: '中' },
  { value: 'fast', label: '快' }
]

export function MotionSpeedSelect() {
  const { speed, setSpeed } = useMotionPolicy()
  return (
    <SettingsCard
      searchId="motion-speed"
      title="动画速度"
      description="调整页面切换、抽屉、浮层和播放器等过渡动效的节奏，切换后立即生效。"
    >
      <ToggleGroup
        aria-label="动画速度"
        value={[speed]}
        onValueChange={(values) => {
          const next = values[0]
          if (next === 'slow' || next === 'medium' || next === 'fast') {
            setSpeed(next)
          }
        }}
      >
        {speedOptions.map(({ value, label }) => (
          <ToggleGroupItem key={value} value={value}>
            {label}
          </ToggleGroupItem>
        ))}
      </ToggleGroup>
    </SettingsCard>
  )
}
