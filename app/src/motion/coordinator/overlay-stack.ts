/**
 * L3: Pure LIFO overlay stack for deterministic Android back-button arbitration,
 * z-index allocation, and top-most interaction ownership.
 * Kept DOM/React-free so it can be unit tested directly in Node.
 */

export interface OverlayLayerEntry {
  id: string
  /** Higher priority always sits above lower priority (e.g. dialog > sheet > drawer). */
  priority: number
  /** Insertion sequence used to break equal-priority ties (LIFO). */
  seq: number
  onDismiss: () => void
}

export type OverlayStackListener = (stack: readonly OverlayLayerEntry[]) => void

export class OverlayStack {
  private layers: OverlayLayerEntry[] = []
  private seq = 0
  private listeners = new Set<OverlayStackListener>()

  push(entry: { id: string; priority?: number; onDismiss: () => void }): () => void {
    const existing = this.layers.findIndex((item) => item.id === entry.id)
    if (existing !== -1) this.layers.splice(existing, 1)
    const next: OverlayLayerEntry = {
      id: entry.id,
      priority: entry.priority ?? 10,
      seq: ++this.seq,
      onDismiss: entry.onDismiss
    }
    this.layers.push(next)
    this.layers.sort((a, b) => a.priority - b.priority || a.seq - b.seq)
    this.emit()
    return () => this.remove(entry.id)
  }

  remove(id: string) {
    const before = this.layers.length
    this.layers = this.layers.filter((item) => item.id !== id)
    if (this.layers.length !== before) this.emit()
  }

  top(): OverlayLayerEntry | undefined {
    return this.layers[this.layers.length - 1]
  }

  /**
   * Dismiss only the top-most overlay layer. Returns true when a layer consumed
   * the back press, false when the stack is empty.
   */
  dismissTop(): boolean {
    const top = this.top()
    if (!top) return false
    top.onDismiss()
    return true
  }

  isTop(id: string): boolean {
    return this.top()?.id === id
  }

  size(): number {
    return this.layers.length
  }

  snapshot(): readonly OverlayLayerEntry[] {
    return this.layers
  }

  subscribe(listener: OverlayStackListener): () => void {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  private emit() {
    const snap = [...this.layers]
    for (const listener of this.listeners) listener(snap)
  }
}

export const OVERLAY_PRIORITY = {
  drawer: 20,
  pushPage: 30,
  sheet: 40,
  sheetPanel: 50,
  dialog: 60
} as const

export const globalOverlayStack = new OverlayStack()
