import { Dialog } from '@base-ui/react/dialog'
import { forwardRef, type ComponentProps } from 'react'
import { cn } from '@/lib/utils'

export const Sheet = Dialog.Root
export const SheetTrigger = Dialog.Trigger
export const SheetClose = Dialog.Close
export const SheetTitle = Dialog.Title
export const SheetDescription = Dialog.Description

export const SheetContent = forwardRef<HTMLDivElement, ComponentProps<typeof Dialog.Popup>>(
  function SheetContent({ className, children, ...props }, ref) {
    return (
      <Dialog.Portal keepMounted>
        {/* Backdrop and panel styles are kept minimal so surface animations do not fight Tailwind utilities. */}
        <Dialog.Backdrop className="settings-sheet-backdrop fixed inset-0 z-50" />
        <Dialog.Popup
          ref={ref}
          finalFocus={props.finalFocus ?? false}
          initialFocus={props.initialFocus ?? false}
          className={cn(
            // The panel's position is driven by the shared progress variable
            // (`transform: translate3d(...)` in styles/settings.css), so no
            // Tailwind transform/transition utilities here — they would fight it.
            'settings-sheet fixed inset-y-0 left-0 z-50 flex w-[min(320px,84vw)] flex-col overflow-hidden border-r bg-background text-foreground shadow-xl',
            className
          )}
          {...props}
        >
          {children}
        </Dialog.Popup>
      </Dialog.Portal>
    )
  }
)
