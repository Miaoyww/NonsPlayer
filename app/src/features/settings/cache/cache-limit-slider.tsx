import { Slider } from '@/components/ui/slider'
import { useEffect, useRef, useState } from 'react'

interface CacheLimitSliderProps {
  label: string
  unit?: string
  value: number
  min: number
  max: number
  disabled?: boolean
  onCommit: (value: number) => void
}

export function CacheLimitSlider({
  label,
  unit = 'MB',
  value,
  min,
  max,
  disabled = false,
  onCommit
}: CacheLimitSliderProps) {
  const [draft, setDraft] = useState(value)
  const [editing, setEditing] = useState(false)
  const [text, setText] = useState(String(value))
  const inputRef = useRef<HTMLInputElement>(null)
  const editingRef = useRef(false)

  useEffect(() => {
    setDraft(value)
  }, [value])

  useEffect(() => {
    if (!editing) return
    inputRef.current?.focus()
    inputRef.current?.select()
  }, [editing])

  function clamp(next: number) {
    return Math.min(max, Math.max(min, Math.round(next)))
  }

  function commit(next: number) {
    const clamped = clamp(next)
    setDraft(clamped)
    if (clamped !== value) onCommit(clamped)
  }

  function beginEdit() {
    if (disabled) return
    editingRef.current = true
    setText(String(draft))
    setEditing(true)
  }

  function finishEdit(apply: boolean) {
    if (!editingRef.current) return
    editingRef.current = false
    setEditing(false)
    if (!apply) return
    const raw = text.trim()
    if (raw === '') return
    const parsed = Number(raw)
    if (Number.isFinite(parsed)) commit(parsed)
  }

  const shownValue = editing && !disabled ? text : draft

  return (
    <div className="flex w-72 items-center gap-3">
      {editing && !disabled ? (
        <input
          ref={inputRef}
          type="number"
          inputMode="numeric"
          min={min}
          max={max}
          step={1}
          aria-label={`${label}（${unit}）`}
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
          aria-label={`修改${label}（${unit}）`}
          title="点击修改"
          disabled={disabled}
          onClick={beginEdit}
        >
          {draft}
        </button>
      )}
      <Slider
        className="min-w-0 flex-1"
        aria-label={label}
        aria-valuetext={`${draft} ${unit}`}
        min={min}
        max={max}
        step={1}
        value={draft}
        disabled={disabled}
        onValueChange={(next) => setDraft(clamp(Number(next)))}
        onValueCommitted={(next) => commit(Number(next))}
      />
      <span className="shrink-0 text-sm text-muted-foreground">{unit}</span>
    </div>
  )
}
