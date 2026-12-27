import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useEffect, useSyncExternalStore, type ReactNode } from 'react'
import { reportCaughtError } from '@/lib/diagnostics'
import { ipc } from '@/lib/ipc'
import type { NonsAccountProvider } from './nons-oauth-provider'

export type NonsAccountUser = {
  displayName: string
  avatar?: string | null
  provider: NonsAccountProvider
  providers: NonsAccountProvider[]
}

export type NonsAccountSession = {
  user: NonsAccountUser
}

type NonsAccountSnapshot =
  | { status: 'loading'; user: null; error?: undefined }
  | { status: 'anonymous'; user: null; error?: string }
  | { status: 'authenticated'; user: NonsAccountUser; error?: string }

export type AuthResult = {
  session: NonsAccountSession | null
  error: string | null
}

const initialSnapshot: NonsAccountSnapshot = { status: 'loading', user: null }
const listeners = new Set<() => void>()
let snapshot: NonsAccountSnapshot = initialSnapshot

function publish(next: NonsAccountSnapshot) {
  snapshot = next
  listeners.forEach((notify) => notify())
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

export const subscribeNonsAccount = subscribe

export function getNonsAccountSnapshot() {
  return snapshot
}

function messageOf(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause)
}

export async function refreshNonsAccount(showLoading = false) {
  if (!isTauri()) {
    publish({ status: 'anonymous', user: null })
    return
  }
  if (showLoading) publish({ status: 'loading', user: null })
  try {
    const session = await ipc.nonsAccountSession()
    if (session) publish({ status: 'authenticated', user: session.user })
    else publish({ status: 'anonymous', user: null })
  } catch (cause) {
    reportCaughtError('app/src/features/account/nons-account-store.ts', cause)
    if (snapshot.status === 'authenticated')
      publish({ status: 'authenticated', user: snapshot.user, error: messageOf(cause) })
    else publish({ status: 'anonymous', user: null, error: messageOf(cause) })
  }
}

export async function startNonsSignIn(provider: NonsAccountProvider) {
  publish({ status: 'anonymous', user: null })
  await ipc.nonsAuthStart(provider)
}

export async function bindNonsProvider(provider: NonsAccountProvider) {
  if (snapshot.status === 'authenticated') publish({ status: 'authenticated', user: snapshot.user })
  await ipc.nonsAuthBindStart(provider)
}

export async function setNonsDisplayProvider(provider: NonsAccountProvider) {
  const session = await ipc.nonsAuthSetDisplayProvider(provider)
  publish({ status: 'authenticated', user: session.user })
}

export function clearNonsAccountError() {
  if (snapshot.status === 'anonymous' && snapshot.error)
    publish({ status: 'anonymous', user: null })
  else if (snapshot.status === 'authenticated' && snapshot.error)
    publish({ status: 'authenticated', user: snapshot.user })
}

export function useNonsAccount() {
  return useSyncExternalStore(subscribe, getNonsAccountSnapshot)
}

export function applyNonsAccountAuthResult(payload: AuthResult) {
  if (payload.session) publish({ status: 'authenticated', user: payload.session.user })
  else if (snapshot.status === 'authenticated')
    publish({
      status: 'authenticated',
      user: snapshot.user,
      error: payload.error ?? '操作失败，请重试'
    })
  else publish({ status: 'anonymous', user: null, error: payload.error ?? '登录失败，请重试' })
}

export function NonsAccountProvider({ children }: { children: ReactNode }) {
  useEffect(() => {
    let disposed = false
    let stop: (() => void) | undefined
    void refreshNonsAccount(true)
    if (!isTauri()) return

    void listen<AuthResult>('nons-auth-result', ({ payload }) => {
      if (!disposed) applyNonsAccountAuthResult(payload)
    }).then((unlisten) => {
      if (disposed) unlisten()
      else stop = unlisten
    })
    return () => {
      disposed = true
      stop?.()
    }
  }, [])
  return children
}
