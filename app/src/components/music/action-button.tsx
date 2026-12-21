import { useMotionPolicy } from '@/motion'
import { Button, type ButtonProps } from '@/components/animate-ui/components/buttons/button'

export function ActionButton(props: ButtonProps) {
  const { mode } = useMotionPolicy()
  const reduced = mode === 'off'
  return <Button type="button" hoverScale={1} tapScale={reduced ? 1 : 0.98} {...props} />
}
