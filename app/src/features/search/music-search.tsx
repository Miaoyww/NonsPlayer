import { reportCaughtError } from '@/lib/diagnostics'
import { getSetting, removeSetting, setSetting, subscribeSetting } from '@/lib/settings-store'
import { useEffect, useRef, useState } from 'react'
import { isTauri } from '@tauri-apps/api/core'
import { Combobox as Primitive } from '@base-ui/react/combobox'
import { History, Search, Trash2, ArrowUpLeft, X } from 'lucide-react'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'
import { ComboboxContent, ComboboxItem, ComboboxList } from '@/components/ui/combobox'
import { useMusicNavigation } from '@/features/workspace/music-navigation'
import { useMusicSources } from '@/features/music/use-music-sources'
import { musicClient } from '@/features/music/client'

const historyKey = 'nons-search-history'
function readHistory(limit = 10): string[] {
  const raw = getSetting(historyKey)
  if (!raw) return []
  try {
    const saved: unknown = JSON.parse(raw)
    if (!Array.isArray(saved)) return []
    return [
      ...new Set(
        saved
          .filter(
            (value): value is string =>
              typeof value === 'string' && value.trim().length > 0 && value.length <= 85
          )
          .map((value) => value.trim())
      )
    ].slice(0, limit)
  } catch (cause) {
    reportCaughtError('app/src/features/search/music-search.tsx', cause)
    return []
  }
}

export function recordSearchHistory(value: string, current: string[], limit: number): string[] {
  const trimmed = value.trim()
  if (!trimmed) return current
  const next = [trimmed, ...current.filter((item) => item !== trimmed)].slice(0, limit)
  void setSetting(historyKey, JSON.stringify(next))
  return next
}

export function removeSearchHistoryItem(value: string, current: string[]): string[] {
  const next = current.filter((item) => item !== value)
  if (next.length) {
    void setSetting(historyKey, JSON.stringify(next))
  } else {
    void removeSetting(historyKey)
  }
  return next
}

export function clearSearchHistory(): void {
  void removeSetting(historyKey)
}

export function useSearchHistory(limit: number) {
  const [history, setHistory] = useState(() => readHistory(limit))
  useEffect(() => {
    setHistory(readHistory(limit))
    return subscribeSetting(historyKey, () => setHistory(readHistory(limit)))
  }, [limit])
  return [history, setHistory] as const
}

export function useSearchSuggestions({
  keyword,
  enabled,
  source,
  revision,
  limit
}: {
  keyword: string
  enabled: boolean
  source: string | undefined
  revision: number
  limit: number
}) {
  const [suggestions, setSuggestions] = useState<string[]>([])
  const [loading, setLoading] = useState(false)

  useEffect(() => {
    let disposed = false
    const trimmed = keyword.trim()
    setSuggestions([])
    if (!trimmed || !enabled || !isTauri() || !source) {
      setLoading(false)
      return
    }
    setLoading(true)
    const timer = window.setTimeout(() => {
      void musicClient
        .query(source, { operation: 'suggestions', keyword: trimmed })
        .then((response) => {
          const items = response.type === 'suggestions' ? response.data : []
          if (!disposed) {
            setSuggestions([...new Set(items)].slice(0, limit))
            setLoading(false)
          }
        })
        .catch((cause) => {
          reportCaughtError('app/src/features/search/music-search.tsx', cause)
          if (!disposed) {
            setSuggestions([])
            setLoading(false)
          }
        })
    }, 250)
    return () => {
      disposed = true
      window.clearTimeout(timer)
    }
  }, [keyword, enabled, source, revision, limit])

  return { suggestions, loading }
}

export function MusicSearch({
  pageMode = false,
  className = 'ml-2',
  align = 'start',
  autoFocus = false,
  onSearched
}: {
  pageMode?: boolean
  className?: string
  align?: 'start' | 'end'
  autoFocus?: boolean
  onSearched?: () => void
} = {}) {
  const { page, navigate } = useMusicNavigation()
  const historyLimit = pageMode ? 20 : 10
  const { preferences, revision } = useMusicSources()
  const source = preferences?.current
  const [keyword, setKeyword] = useState(page.view === 'search' ? page.query : '')
  const [history, setHistory] = useSearchHistory(historyLimit)
  const [focused, setFocused] = useState(false)
  const [open, setOpen] = useState(false)
  const [composing, setComposing] = useState(false)
  const { suggestions } = useSearchSuggestions({
    keyword,
    enabled: focused && !composing,
    source,
    revision,
    limit: pageMode ? 10 : 5
  })
  const input = useRef<HTMLInputElement>(null)
  const anchor = useRef<HTMLFormElement>(null)
  const showingHistory = !keyword.trim()
  const items = showingHistory ? history : suggestions
  useEffect(() => {
    if (page.view === 'search') setKeyword(page.query)
    setOpen(false)
  }, [page])
  useEffect(() => {
    if (!keyword.trim()) {
      setOpen(focused && !composing)
      return
    }
    setOpen(focused && !composing && suggestions.length > 0)
  }, [keyword, focused, composing, suggestions.length])
  useEffect(() => {
    if (!autoFocus) return
    const frame = requestAnimationFrame(() => {
      input.current?.focus()
    })
    return () => cancelAnimationFrame(frame)
  }, [autoFocus])
  function search(value: string) {
    if (!value.trim() || composing) return
    setHistory(recordSearchHistory(value, history, historyLimit))
    setKeyword(value)
    setOpen(false)
    input.current?.blur()
    onSearched?.()
    navigate('search', value.trim())
  }
  if (pageMode)
    return (
      <div className="mobile-search-entry">
        <form
          className="mobile-search-form"
          onSubmit={(event) => {
            event.preventDefault()
            search(keyword)
          }}
        >
          <Search className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
          <Input
            ref={input}
            type="search"
            inputMode="search"
            enterKeyHint="search"
            data-global-music-search
            aria-label="搜索音乐"
            placeholder="歌曲、歌手、歌单或专辑"
            maxLength={85}
            value={keyword}
            onChange={(event) => setKeyword(event.target.value)}
            onFocus={() => setFocused(true)}
            onBlur={() => setFocused(false)}
            onCompositionStart={() => setComposing(true)}
            onCompositionEnd={() => setComposing(false)}
            className="mobile-search-input min-w-0 flex-1 border-0 bg-transparent px-0 shadow-none focus-visible:border-transparent focus-visible:ring-0"
          />
          {keyword && (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="mobile-search-clear"
              aria-label="清空搜索"
              onClick={() => {
                setKeyword('')
                setOpen(false)
                if (page.view === 'search' && page.query) navigate('search', '')
              }}
            >
              <X className="size-4" aria-hidden="true" />
            </Button>
          )}
          {keyword.trim() && (
            <Button
              type="submit"
              variant="ghost"
              className="mobile-search-submit"
              disabled={composing}
            >
              搜索
            </Button>
          )}
        </form>
        {showingHistory ? (
          <section className="mobile-search-history" aria-label="搜索记录">
            <div className="mb-2.5 flex items-center justify-between">
              <h2 className="text-sm font-semibold text-muted-foreground">最近搜索</h2>
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label="清空搜索记录"
                disabled={!history.length}
                onClick={() => {
                  setHistory([])
                  void removeSetting(historyKey)
                }}
              >
                <Trash2 className="size-4" aria-hidden="true" />
              </Button>
            </div>
            {history.length ? (
              <div className="flex flex-wrap gap-2">
                {history.map((value) => (
                  <Button
                    key={value}
                    variant="secondary"
                    className="mobile-search-history-chip max-w-full rounded-full"
                    onClick={() => search(value)}
                  >
                    <History className="size-3.5" aria-hidden="true" />
                    <span className="truncate">{value}</span>
                  </Button>
                ))}
              </div>
            ) : (
              <p className="py-6 text-sm text-muted-foreground">
                搜索喜欢的音乐，记录会显示在这里。
              </p>
            )}
          </section>
        ) : focused && !composing && suggestions.length > 0 ? (
          <section className="mobile-search-suggestions" aria-label="搜索补完">
            <h2 className="mb-2 text-sm font-semibold text-muted-foreground">搜索建议</h2>
            <div className="mobile-search-suggestions-list">
              {suggestions.map((value) => (
                <Button
                  key={value}
                  variant="ghost"
                  className="mobile-search-suggestion-item w-full justify-start"
                  onPointerDown={(event) => event.preventDefault()}
                  onClick={() => search(value)}
                >
                  <Search aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate text-left">{value}</span>
                  <ArrowUpLeft aria-hidden="true" />
                </Button>
              ))}
            </div>
          </section>
        ) : null}
      </div>
    )
  return (
    <div className={`titlebar-search-slot ${className}`}>
      <Primitive.Root
        items={items}
        filter={null}
        value={null}
        inputValue={keyword}
        onInputValueChange={(value, details) => {
          // Closing the popup must not reset this search field to the null selection.
          if (details.reason === 'input-clear') {
            details.cancel()
            return
          }
          setKeyword(value)
        }}
        open={open && focused && !composing && items.length > 0}
        onOpenChange={setOpen}
        onValueChange={(value) => {
          if (typeof value === 'string') search(value)
        }}
      >
        <form
          ref={anchor}
          className="titlebar-search"
          onSubmit={(event) => {
            event.preventDefault()
            search(keyword)
          }}
        >
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label="展开音乐搜索"
            onClick={() => input.current?.focus()}
          >
            <Search aria-hidden="true" />
          </Button>
          <Primitive.Input
            data-global-music-search
            ref={input}
            aria-label="搜索音乐"
            placeholder="搜索音乐"
            maxLength={85}
            onFocus={() => {
              setFocused(true)
              setOpen(true)
            }}
            onBlur={() => setFocused(false)}
            onCompositionStart={() => setComposing(true)}
            onCompositionEnd={() => setComposing(false)}
          />
        </form>
        <ComboboxContent anchor={anchor} align={align} className="titlebar-search-suggestions">
          <p className="px-3 pb-1 pt-3 text-xs text-muted-foreground">
            {showingHistory ? '搜索历史' : '搜索建议'}
          </p>
          <ComboboxList>
            {(value: string) => (
              <ComboboxItem key={value} value={value}>
                {showingHistory ? <History aria-hidden="true" /> : <Search aria-hidden="true" />}
                <span className="truncate">{value}</span>
              </ComboboxItem>
            )}
          </ComboboxList>
        </ComboboxContent>
      </Primitive.Root>
    </div>
  )
}
