import type { ButtonHTMLAttributes } from 'react'

export function MobileSheetMenuItem(props: ButtonHTMLAttributes<HTMLButtonElement>) {
  return <button type="button" role="menuitem" {...props} />
}
