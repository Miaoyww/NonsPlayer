import { Button } from '@/components/ui/button'
import { Slider } from '@/components/ui/slider'
import { cn } from 'cn'
import { useEffect, useRef, useState } from 'react'

interface NumberSliderProps {
  label: string
  value: number
  min: number
  max: number
  step?: number
  unit?: string
  disabled?: boolean
  defaultValue?: number
  showReset?: boolean
  className?: string
  formatValue?: (value: number) => string
  parseValue?: (text: string) => number
  onValueChange?: (value: number) => void
  onCommit?: (value: number) => void
}

function decimalPlaces(step: number) {
  const text = String(step)
  const index = text.indexOf('.')
  return index === -1 ? 0 : text.length - index - 1
}

function NumberSliderBase({
  label,
  value,
  min,
  max,
  step = 1,
  unit,
  disabled = false,
  defaultValue,
  showReset = false,
  className,
  formatValue,
  parseValue,
  onValueChange,
  onCommit,
  showSlider = true
}: NumberSliderProps & { showSlider?: boolean }) {
  const [draft, setDraft] = useState(value)
  const [editing, setEditing] = useState(false)
  const [text, setText] = useState(() => format(value))
  const inputRef = useRef<HTMLInputElement>(null)
  const editingRef = useRef(false)

  function format(next: number) {
    return formatValue ? formatValue(next) : String(next)
  }

  useEffect(() => {
    setDraft(value)
  }, [value])

  useEffect(() => {
    if (!editing) return
    inputRef.current?.focus()
    inputRef.current?.select()
  }, [editing])

  const factor = 10 ** decimalPlaces(step)

  function clamp(next: number) {
    return Math.min(max, Math.max(min, Math.round(next * factor) / factor))
  }

  function update(next: number) {
    const clamped = clamp(next)
    setDraft(clamped)
    if (clamped !== draft) onValueChange?.(clamped)
  }

  function commit(next: number) {
    const clamped = clamp(next)
    setDraft(clamped)
    if (clamped === value) return
    onValueChange?.(clamped)
    onCommit?.(clamped)
  }

  function beginEdit() {
    if (disabled) return
    editingRef.current = true
    setText(format(draft))
    setEditing(true)
  }

  function finishEdit(apply: boolean) {
    if (!editingRef.current) return
    editingRef.current = false
    setEditing(false)
    if (!apply) return
    const raw = text.trim()
    if (raw === '') return
    const parsed = parseValue ? parseValue(raw) : Number(raw)
    if (Number.isFinite(parsed)) commit(parsed)
  }

  function reset() {
    if (defaultValue === undefined) return
    editingRef.current = false
    setEditing(false)
    commit(defaultValue)
  }

  const display = format(draft)
  const shownValue = editing && !disabled ? text : display
  const valueText = unit === '%' ? `${display}%` : unit ? `${display} ${unit}` : display

  return (
    <div className={cn('flex w-80 items-center gap-3', className)}>
      {editing && !disabled ? (
        <input
          ref={inputRef}
          type="number"
          inputMode="decimal"
          min={min}
          max={max}
          step={step}
          aria-label={unit ? `${label}（${unit}）` : label}
          className="music-input h-7 w-16 shrink-0 px-2 text-right text-sm tabular-nums"
          value={shownValue}
          onChange={(event) => setText(event.target.value)}
          onBlur={() => finishEdit(true)}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault()
              finishEdit(true)
            } else if (event.key === 'Escape') {
              event.preventDefault()
              finishEdit(false)
            }
          }}
        />
      ) : (
        <button
          type="button"
          className="h-7 w-16 shrink-0 cursor-text rounded-md px-1 text-right text-sm tabular-nums transition-colors hover:bg-muted focus-visible:ring-[3px] focus-visible:ring-ring/50 focus-visible:outline-none disabled:pointer-events-none disabled:opacity-50"
          aria-label={unit ? `修改${label}（${unit}）` : `修改${label}`}
          title="点击修改"
          disabled={disabled}
          onClick={beginEdit}
        >
          {shownValue}
        </button>
      )}
      {showSlider && (
        <Slider
          className="min-w-0 flex-1"
          aria-label={label}
          aria-valuetext={valueText}
          min={min}
          max={max}
          step={step}
          value={draft}
          disabled={disabled}
          onValueChange={(next) => update(Number(next))}
          onValueCommitted={(next) => commit(Number(next))}
        />
      )}
      {unit && <span className="shrink-0 text-sm text-muted-foreground">{unit}</span>}
      {showReset && defaultValue !== undefined && (
        <Button variant="ghost" size="sm" disabled={disabled} onClick={reset}>
          恢复默认
        </Button>
      )}
    </div>
  )
}

export function NumberSlider(props: NumberSliderProps) {
  return <NumberSliderBase {...props} />
}

export function MobileNumberSlider(props: NumberSliderProps) {
  return <NumberSliderBase {...props} showSlider={false} />
}
