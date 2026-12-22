/**
 * L1: Global Gesture Arena ensuring only one gesture owner consumes pointer
 * events at a time (e.g. prevents TabPager, Drawer, and Sheet from fighting).
 */

export type GestureOwnerId = string

export class GestureArena {
  private owner: GestureOwnerId | null = null
  private pointerId: number | null = null

  claim(owner: GestureOwnerId, pointerId: number): boolean {
    if (this.owner !== null && this.owner !== owner && this.pointerId === pointerId) {
      return false
    }
    if (this.owner !== null && this.owner !== owner) {
      return false
    }
    this.owner = owner
    this.pointerId = pointerId
    return true
  }

  owns(owner: GestureOwnerId, pointerId?: number): boolean {
    if (this.owner !== owner) return false
    return pointerId === undefined || this.pointerId === pointerId
  }

  release(owner: GestureOwnerId, pointerId?: number) {
    if (this.owner !== owner) return
    if (pointerId !== undefined && this.pointerId !== pointerId) return
    this.owner = null
    this.pointerId = null
  }

  current(): GestureOwnerId | null {
    return this.owner
  }

  reset() {
    this.owner = null
    this.pointerId = null
  }
}

export const globalGestureArena = new GestureArena()
