/**
 * Public entrypoint for the 5-layer mobile motion kernel.
 * Feature modules should import from `@/motion` rather than `motion/react` directly.
 */
export {
  applyMotionTokensToRoot,
  isMotionSpeed,
  MOTION_EASE,
  MOTION_EASE_CSS,
  MOTION_MATRIX,
  MOTION_MODE_EVENT,
  MOTION_MODE_STORAGE_KEY,
  MOTION_SPEED_EVENT,
  MOTION_SPEED_SCALE,
  MOTION_SPEED_STORAGE_KEY,
  SURFACE_Z,
  pagePushTransition,
  resolveMotionTokens,
  type MotionMode,
  type MotionSpeed,
  type MotionTimingMatrix
} from './tokens'
export {
  MotionPolicyProvider,
  setMotionMode,
  setMotionSpeed,
  useMotionMode,
  useMotionPolicy,
  useMotionSpeed
} from './policy'
export {
  globalOverlayStack,
  OVERLAY_PRIORITY,
  OverlayStack,
  useIsTopOverlay,
  useOverlayLayer
} from './coordinator/use-overlay-layer'
export {
  clamp,
  defaultGestureThresholds,
  lockGestureAxis,
  pushGestureSample,
  rubberBand,
  sampleVelocity,
  shouldCommitGesture,
  type GestureAxis,
  type GestureSample,
  type GestureThresholds
} from './gesture/math'
export { GestureArena, globalGestureArena, type GestureOwnerId } from './gesture/arena'
export { useGesture, type UseGestureOptions } from './gesture/use-gesture'
export { createProgressChannel, type ProgressChannel } from './surfaces/progress-channel'
export {
  DismissibleSheetSurface,
  type DismissibleSheetSurfaceProps
} from './surfaces/dismissible-sheet'
export { DrawerSurface, type DrawerSurfaceProps } from './surfaces/drawer'
export { FloatingChromeSurface, type FloatingChromeSurfaceProps } from './surfaces/floating-chrome'
