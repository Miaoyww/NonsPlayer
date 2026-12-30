import { createContext, useCallback, useContext, useMemo, useState, type ReactNode } from 'react'
import type { LibraryTab } from '@/features/library/shared/library-api'

export type LibraryViewMode = 'carousel' | 'grid'

interface LibraryViewState {
  tab: LibraryTab
  setTab: (tab: LibraryTab) => void
  viewMode: LibraryViewMode
  setViewMode: (mode: LibraryViewMode) => void
  toggleViewMode: () => void
  readOnly: boolean
  setReadOnly: (value: boolean) => void
}

const LibraryViewContext = createContext<LibraryViewState | null>(null)

export function LibraryViewProvider({ children }: { children: ReactNode }) {
  const [tab, setTab] = useState<LibraryTab>('playlist')
  const [viewMode, setViewMode] = useState<LibraryViewMode>('carousel')
  const [readOnly, setReadOnly] = useState(false)

  const toggleViewMode = useCallback(() => {
    setViewMode((current) => (current === 'carousel' ? 'grid' : 'carousel'))
  }, [])

  const value = useMemo<LibraryViewState>(
    () => ({
      tab,
      setTab,
      viewMode,
      setViewMode,
      toggleViewMode,
      readOnly,
      setReadOnly
    }),
    [readOnly, tab, toggleViewMode, viewMode]
  )

  return <LibraryViewContext.Provider value={value}>{children}</LibraryViewContext.Provider>
}

export function useLibraryViewState() {
  const value = useContext(LibraryViewContext)
  if (!value) throw new Error('LibraryViewProvider is required')
  return value
}
