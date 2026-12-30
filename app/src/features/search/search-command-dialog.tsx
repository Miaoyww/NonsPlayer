import { Dialog as DialogPrimitive } from '@base-ui/react/dialog'
import { ArrowRight, History, Search, Trash2, X } from 'lucide-react'
import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type RefObject
} from 'react'
import { ActionButton } from '@/components/music/action-button'
import { Dialog, DialogOverlay, DialogPortal } from '@/components/ui/dialog'
import { Kbd } from '@/components/ui/kbd'
import { useMusicSources } from '@/features/music/use-music-sources'
import { nextFocusedIndex } from '@/features/queue/queue-command-utils'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import {
  clearSearchHistory,
  recordSearchHistory,
  removeSearchHistoryItem,
  useSearchHistory,
  useSearchSuggestions
} from './music-search'

const HISTORY_LIMIT = 20
const SUGGESTION_LIMIT = 10

interface SearchCommandItem {
  id: string
  value: string
  kind: 'query' | 'suggestion' | 'history'
}

function SearchCommandContent({
  inputRef,
  onClose
}: {
  inputRef: RefObject<HTMLInputElement | null>
  onClose: () => void
}) {
  const { page, navigate } = useMusicNavigation()
  const { preferences, revision } = useMusicSources()
  const source = preferences?.current
  const [keyword, setKeyword] = useState(page.view === 'search' ? page.query : '')
  const [composing, setComposing] = useState(false)
  const [focusedIndex, setFocusedIndex] = useState(0)
  const [history, setHistory] = useSearchHistory(HISTORY_LIMIT)
  const { suggestions, loading } = useSearchSuggestions({
    keyword,
    enabled: !composing,
    source,
    revision,
    limit: SUGGESTION_LIMIT
  })
  const rowRefs = useRef<(HTMLDivElement | null)[]>([])

  const trimmed = keyword.trim()
  const showingHistory = !trimmed

  const items = useMemo<SearchCommandItem[]>(() => {
    if (showingHistory) {
      return history.map((value) => ({ id: `history:${value}`, value, kind: 'history' }))
    }
    const deduped = suggestions.filter((value) => value !== trimmed)
    return [
      { id: `query:${trimmed}`, value: trimmed, kind: 'query' },
      ...deduped.map((value) => ({ id: `suggestion:${value}`, value, kind: 'suggestion' as const }))
    ]
  }, [showingHistory, history, suggestions, trimmed])

  useEffect(() => {
    if (focusedIndex >= items.length) {
      setFocusedIndex(Math.max(0, items.length - 1))
    }
  }, [items.length, focusedIndex])

  useEffect(() => {
    const frame = requestAnimationFrame(() => {
      inputRef.current?.select()
    })
    return () => cancelAnimationFrame(frame)
  }, [inputRef])

  function submitSearch(value: string) {
    const next = value.trim()
    if (!next || composing) return
    setHistory(recordSearchHistory(next, history, HISTORY_LIMIT))
    onClose()
    navigate('search', next)
  }

  function handleKeyDown(event: ReactKeyboardEvent<HTMLDivElement>) {
    if (event.nativeEvent.isComposing || composing) return
    if ((event.key === 'ArrowDown' || event.key === 'ArrowUp') && items.length > 0) {
      event.preventDefault()
      const delta = event.key === 'ArrowDown' ? 1 : -1
      const next = nextFocusedIndex(focusedIndex, delta, items.length)
      setFocusedIndex(next)
      rowRefs.current[next]?.scrollIntoView({ block: 'nearest' })
      return
    }
    if (event.key === 'Enter') {
      const target = event.target as HTMLElement
      if (target.closest('button')) return
      const active = items[focusedIndex]
      const value = active?.value ?? trimmed
      if (!value) return
      event.preventDefault()
      submitSearch(value)
    }
  }

  const metaLeft = showingHistory
    ? '最近搜索'
    : loading
      ? '搜索建议 · 加载中…'
      : suggestions.length > 0
        ? '搜索建议'
        : '直接搜索'

  const metaRight = showingHistory
    ? history.length > 0
      ? `${history.length} 条记录`
      : ''
    : suggestions.length > 0
      ? `${suggestions.length} 条建议`
      : 'Enter 搜索'

  return (
    <div className="queue-command-shell" onKeyDown={handleKeyDown}>
      <DialogPrimitive.Title className="sr-only">搜索音乐</DialogPrimitive.Title>
      <header className="queue-command-header">
        <Search className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
        <input
          ref={inputRef}
          type="text"
          enterKeyHint="search"
          maxLength={85}
          data-global-music-search
          className="queue-command-search-input"
          aria-label="搜索音乐"
          placeholder="搜索歌曲、歌手、专辑或歌单…"
          value={keyword}
          onChange={(event) => {
            setKeyword(event.target.value)
            setFocusedIndex(0)
          }}
          onCompositionStart={() => setComposing(true)}
          onCompositionEnd={() => setComposing(false)}
        />
        <div className="flex shrink-0 items-center gap-1">
          {keyword && (
            <ActionButton
              variant="ghost"
              size="icon-sm"
              aria-label="清空输入"
              title="清空输入"
              onClick={() => {
                setKeyword('')
                setFocusedIndex(0)
                inputRef.current?.focus()
              }}
            >
              <X aria-hidden="true" />
            </ActionButton>
          )}
          {showingHistory && history.length > 0 && (
            <ActionButton
              variant="ghost"
              size="icon-sm"
              aria-label="清空搜索历史"
              title="清空搜索历史"
              onClick={() => {
                setHistory([])
                clearSearchHistory()
                inputRef.current?.focus()
              }}
            >
              <Trash2 aria-hidden="true" />
            </ActionButton>
          )}
          <ActionButton
            variant="ghost"
            size="icon-sm"
            aria-label="执行搜索"
            title="搜索"
            disabled={!trimmed || composing}
            onClick={() => submitSearch(trimmed)}
          >
            <ArrowRight aria-hidden="true" />
          </ActionButton>
        </div>
      </header>

      <div className="queue-command-meta">
        <span>{metaLeft}</span>
        <span className="tabular-nums">{metaRight}</span>
      </div>

      <div className="queue-command-scroll">
        {items.length > 0 ? (
          <div role="listbox" aria-label={showingHistory ? '最近搜索' : '搜索建议'}>
            {items.map((item, index) => {
              const focused = index === focusedIndex
              const isQuery = item.kind === 'query'
              const isHistory = item.kind === 'history'
              return (
                <div
                  key={item.id}
                  ref={(node) => {
                    rowRefs.current[index] = node
                  }}
                  role="option"
                  aria-selected={focused}
                  data-focused={focused}
                  className="queue-command-row min-h-11 h-auto!"
                  onMouseEnter={() => setFocusedIndex(index)}
                  onClick={(event) => {
                    if ((event.target as HTMLElement).closest('button')) return
                    submitSearch(item.value)
                  }}
                >
                  <span className="queue-command-index" aria-hidden="true">
                    {isHistory ? <History className="size-4" /> : <Search className="size-4" />}
                  </span>
                  <span className="min-w-0 flex-1 truncate text-sm font-medium">
                    {isQuery ? `搜索「${item.value}」` : item.value}
                  </span>
                  {isQuery && (
                    <span className="shrink-0 text-xs text-muted-foreground">回车搜索</span>
                  )}
                  {isHistory && (
                    <button
                      type="button"
                      className="queue-command-remove"
                      aria-label={`移除搜索记录：${item.value}`}
                      title="移除此条记录"
                      onClick={(event) => {
                        event.stopPropagation()
                        setHistory(removeSearchHistoryItem(item.value, history))
                        inputRef.current?.focus()
                      }}
                    >
                      <X className="size-3.5" aria-hidden="true" />
                    </button>
                  )}
                </div>
              )
            })}
          </div>
        ) : (
          <p className="py-16 text-center text-sm text-muted-foreground">
            输入关键词搜索歌曲、歌手、专辑或歌单
          </p>
        )}
      </div>

      <footer className="queue-command-footer">
        <div className="queue-command-hints">
          <span>
            <Kbd>↑</Kbd>
            <Kbd>↓</Kbd>
            选择
          </span>
          <span>
            <Kbd>Enter</Kbd>
            搜索
          </span>
          <span>
            <Kbd>Esc</Kbd>
            关闭
          </span>
        </div>
        <span>{showingHistory ? '搜索记录保存在本地' : '按 Enter 跳转搜索结果页'}</span>
      </footer>
    </div>
  )
}

export function SearchCommandDialog({
  open,
  onOpenChange
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const inputRef = useRef<HTMLInputElement>(null)
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogPortal>
        <DialogOverlay className="queue-command-overlay" />
        <DialogPrimitive.Popup
          initialFocus={inputRef}
          className="queue-command-dialog"
          aria-label="搜索音乐"
        >
          {open && <SearchCommandContent inputRef={inputRef} onClose={() => onOpenChange(false)} />}
        </DialogPrimitive.Popup>
      </DialogPortal>
    </Dialog>
  )
}
