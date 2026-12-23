'use client'

import * as React from 'react'
import { Dialog as DialogPrimitive } from '@base-ui/react/dialog'
import { AnimatePresence, motion, useReducedMotion, type HTMLMotionProps } from 'motion/react'

import { useControlledState } from '@/hooks/use-controlled-state'
import { getStrictContext } from '@/lib/get-strict-context'
import { isAndroid } from '@/lib/platform'
import { useMotionPolicy } from '@/motion'

type DialogContextType = {
  isOpen: boolean
  setIsOpen: DialogProps['onOpenChange']
}

const [DialogProvider, useDialog] = getStrictContext<DialogContextType>('DialogContext')

type DialogProps = React.ComponentProps<typeof DialogPrimitive.Root>

function Dialog(props: DialogProps) {
  const [isOpen, setIsOpen] = useControlledState({
    value: props?.open,
    defaultValue: props?.defaultOpen,
    onChange: props?.onOpenChange
  })

  return (
    <DialogProvider value={{ isOpen, setIsOpen }}>
      <DialogPrimitive.Root data-slot="dialog" {...props} onOpenChange={setIsOpen} />
    </DialogProvider>
  )
}

type DialogTriggerProps = React.ComponentProps<typeof DialogPrimitive.Trigger>

function DialogTrigger(props: DialogTriggerProps) {
  return <DialogPrimitive.Trigger data-slot="dialog-trigger" {...props} />
}

type DialogPortalProps = Omit<React.ComponentProps<typeof DialogPrimitive.Portal>, 'keepMounted'>

function DialogPortal(props: DialogPortalProps) {
  const { isOpen } = useDialog()

  return (
    <AnimatePresence>
      {isOpen && <DialogPrimitive.Portal data-slot="dialog-portal" keepMounted {...props} />}
    </AnimatePresence>
  )
}

type DialogBackdropProps = Omit<React.ComponentProps<typeof DialogPrimitive.Backdrop>, 'render'> &
  HTMLMotionProps<'div'>

function DialogBackdrop({
  transition = { duration: 0.2, ease: 'easeInOut' },
  ...props
}: DialogBackdropProps) {
  const reducedMotion = useReducedMotion()
  const { mode: motionMode, speedScale } = useMotionPolicy()
  const resolvedTransition =
    reducedMotion || motionMode === 'off'
      ? { duration: 0 }
      : transition && typeof transition === 'object' && 'duration' in transition && typeof transition.duration === 'number'
        ? { ...transition, duration: transition.duration * speedScale }
        : transition
  return (
    <DialogPrimitive.Backdrop
      data-slot="dialog-backdrop"
      render={
        <motion.div
          key="dialog-backdrop"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={resolvedTransition}
          {...props}
        />
      }
    />
  )
}

type DialogFlipDirection = 'top' | 'bottom' | 'left' | 'right'

type DialogPopupProps = Omit<React.ComponentProps<typeof DialogPrimitive.Popup>, 'render'> &
  HTMLMotionProps<'div'> & {
    from?: DialogFlipDirection
  }

function DialogPopup({
  from = 'top',
  initialFocus,
  finalFocus,
  transition,
  ...props
}: DialogPopupProps) {
  const mobile = isAndroid()
  const reducedMotion = useReducedMotion()
  const defaultTransition = mobile
    ? { type: 'spring' as const, stiffness: 320, damping: 28 }
    : { type: 'spring' as const, stiffness: 150, damping: 25 }
  const activeTransition = transition ?? defaultTransition

  if (mobile) {
    const initialY = from === 'bottom' ? 16 : from === 'top' ? -12 : 0
    const initialX = from === 'right' ? 16 : from === 'left' ? -16 : 0
    return (
      <DialogPrimitive.Popup
        initialFocus={initialFocus}
        finalFocus={finalFocus}
        render={
          <motion.div
            key="dialog-popup"
            data-slot="dialog-popup"
            initial={reducedMotion ? false : { opacity: 0, x: initialX, y: initialY, scale: 0.96 }}
            animate={{ opacity: 1, x: 0, y: 0, scale: 1 }}
            exit={reducedMotion ? undefined : { opacity: 0, x: initialX, y: initialY, scale: 0.96 }}
            transition={reducedMotion ? { duration: 0 } : activeTransition}
            {...props}
          />
        }
      />
    )
  }

  const initialRotation = from === 'bottom' || from === 'left' ? '20deg' : '-20deg'
  const isVertical = from === 'top' || from === 'bottom'
  const rotateAxis = isVertical ? 'rotateX' : 'rotateY'

  return (
    <DialogPrimitive.Popup
      initialFocus={initialFocus}
      finalFocus={finalFocus}
      render={
        <motion.div
          key="dialog-popup"
          data-slot="dialog-popup"
          initial={
            reducedMotion
              ? false
              : {
                  opacity: 0,
                  filter: 'blur(4px)',
                  transform: `perspective(500px) ${rotateAxis}(${initialRotation}) scale(0.8)`
                }
          }
          animate={{
            opacity: 1,
            filter: 'blur(0px)',
            transform: `perspective(500px) ${rotateAxis}(0deg) scale(1)`
          }}
          exit={
            reducedMotion
              ? undefined
              : {
                  opacity: 0,
                  filter: 'blur(4px)',
                  transform: `perspective(500px) ${rotateAxis}(${initialRotation}) scale(0.8)`
                }
          }
          transition={reducedMotion ? { duration: 0 } : activeTransition}
          {...props}
        />
      }
    />
  )
}

type DialogCloseProps = React.ComponentProps<typeof DialogPrimitive.Close>

function DialogClose(props: DialogCloseProps) {
  return <DialogPrimitive.Close data-slot="dialog-close" {...props} />
}

type DialogHeaderProps = React.ComponentProps<'div'>

function DialogHeader(props: DialogHeaderProps) {
  return <div data-slot="dialog-header" {...props} />
}

type DialogFooterProps = React.ComponentProps<'div'>

function DialogFooter(props: DialogFooterProps) {
  return <div data-slot="dialog-footer" {...props} />
}

type DialogTitleProps = React.ComponentProps<typeof DialogPrimitive.Title>

function DialogTitle(props: DialogTitleProps) {
  return <DialogPrimitive.Title data-slot="dialog-title" {...props} />
}

type DialogDescriptionProps = React.ComponentProps<typeof DialogPrimitive.Description>

function DialogDescription(props: DialogDescriptionProps) {
  return <DialogPrimitive.Description data-slot="dialog-description" {...props} />
}

export {
  Dialog,
  DialogPortal,
  DialogBackdrop,
  DialogClose,
  DialogTrigger,
  DialogPopup,
  DialogHeader,
  DialogFooter,
  DialogTitle,
  DialogDescription,
  useDialog,
  type DialogProps,
  type DialogTriggerProps,
  type DialogPortalProps,
  type DialogCloseProps,
  type DialogBackdropProps,
  type DialogPopupProps,
  type DialogHeaderProps,
  type DialogFooterProps,
  type DialogTitleProps,
  type DialogDescriptionProps,
  type DialogContextType,
  type DialogFlipDirection
}
