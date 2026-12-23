/* eslint-disable react-refresh/only-export-components */
import { createContext, useContext, useState } from 'react'

export interface DaemonConfig {
  base: string
  token: string
  session: string
  workspaceRoot: string
}

export interface DaemonContextValue extends DaemonConfig {
  setSession: (session: string) => void
}

/** What the host's build supplies; `?base=` in the page address overrides `daemonUrl`. */
export interface DaemonDefaults {
  daemonUrl?: string
  /** Bearer token. Hosts pass one only in a development build. */
  token?: string
}

function readConfig({ daemonUrl, token }: DaemonDefaults): DaemonConfig {
  const p = new URLSearchParams(window.location.search)
  return {
    base: p.get('base') || daemonUrl || window.location.origin,
    token: token ?? '',
    session: p.get('session') || 'default',
    workspaceRoot: p.get('workspace') || '',
  }
}

export function daemonHeaders(token: string): Record<string, string> {
  const h: Record<string, string> = { 'Content-Type': 'application/json' }
  if (token) h['Authorization'] = `Bearer ${token}`
  return h
}

export const DAEMON_CALL_TIMEOUT_MS = 30_000

export function daemonFetch(
  input: string,
  init: RequestInit = {},
  timeoutMs: number = DAEMON_CALL_TIMEOUT_MS,
): Promise<Response> {
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), timeoutMs)
  init.signal?.addEventListener('abort', () => controller.abort())
  return fetch(input, { ...init, signal: controller.signal }).finally(() => clearTimeout(timer))
}

export function eventStreamUrl(base: string, session: string, after: number): string {
  const url = new URL(`${base}/sessions/${session}/events`)
  url.searchParams.set('after', String(after))
  return url.toString()
}

const DaemonContext = createContext<DaemonContextValue>({
  base: '',
  token: '',
  session: 'default',
  workspaceRoot: '',
  setSession: () => {},
})

export function DaemonProvider({ children, daemonUrl, token }: DaemonDefaults & { children: React.ReactNode }) {
  const [cfg, setCfg] = useState(() => readConfig({ daemonUrl, token }))
  const setSession = (session: string) => {
    const nextSession = session.trim()
    if (!nextSession) return
    setCfg((current) => ({ ...current, session: nextSession }))
    const url = new URL(window.location.href)
    url.searchParams.set('session', nextSession)
    window.history.replaceState(null, '', url.toString())
  }
  return <DaemonContext.Provider value={{ ...cfg, setSession }}>{children}</DaemonContext.Provider>
}

export function useDaemon(): DaemonContextValue {
  return useContext(DaemonContext)
}
