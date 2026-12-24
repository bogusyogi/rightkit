/* eslint-disable react-refresh/only-export-components */
import { createContext, useCallback, useContext, useEffect, useRef, useState } from 'react'
import { useDaemon, daemonFetch, daemonHeaders, eventStreamUrl } from './DaemonContext.js'
import { type UsageState, EMPTY_USAGE } from './usage.js'
import { buildSessionMessageBody, hasOutgoingPayload } from './messagePayload.js'
import {
  messageFromProtocolEvent,
  type ProtocolEvent,
  type UsageUpdated,
} from './sessionEventFormat.js'

// ── UI message model ──────────────────────────────────────────────────────────

export type Role = 'user' | 'assistant' | 'tool' | 'approval' | 'error'

// Kinds the daemon never stores: each carries the number of the newest stored event.
const LIVE_ONLY_KINDS = new Set(['assistantDelta', 'toolOutputDelta', 'toolArgumentsPartial', 'persistenceFailed'])

/** The resume cursor once `ev` is applied, or null when `ev` is not to be applied. */
export function streamCursorAfter(ev: { $kind: string; seq: number }, cursor: number): number | null {
  // A resync request numbers itself past every stored event: it is never a position.
  if (ev.$kind === 'streamResyncRequired') return null
  if (LIVE_ONLY_KINDS.has(ev.$kind)) return cursor
  return ev.seq <= cursor ? null : ev.seq
}

export interface Attachment {
  type: 'image'
  data: string
  mimeType: string
}

export interface Msg {
  id: string
  role: Role
  text: string
  toolCallId?: string
  streaming?: boolean
  nonce?: string
  attachments?: Attachment[]
}

export type SessionEffort = 'low' | 'medium' | 'high'

export interface CreateSessionRequest {
  workspaceRoot: string
  title?: string
  model?: string
  allowedTools?: string[]
  disallowedTools?: string[]
  executionBackend?: string
  effort?: SessionEffort
  thinkingBudgetTokens?: number
  disableThinking?: boolean
}

interface SessionRow {
  id: string
  title: string
  model: string
  activeSkills?: string[]
  executionBackend?: string | null
  executionNetworkProfile?: string | null
  thinkingBudgetTokens?: number | null
  disableThinking?: boolean
}

const STREAM_REVISION_2_ENABLED = false
const STREAM_DEAD_BOUND_MS = 45_000

/** The daemon did not confirm a message. The context's `lateNonce` takes this `nonce` if the feed shows the message after all. */
export class UnconfirmedMessageError extends Error {
  readonly nonce: string

  constructor(message: string, nonce: string) {
    super(message)
    this.name = 'UnconfirmedMessageError'
    this.nonce = nonce
  }
}

interface Attempt {
  session: string
  content: string
  nonce: string
  /** The feed already lists the message. */
  listed: boolean
  /** The daemon refused it, so the feed showing it does not mean that it ran. */
  refused: boolean
}

function readSseMessages(buffer: string, onData: (data: string) => void): string {
  let remaining = buffer
  while (true) {
    const lfLf = remaining.indexOf('\n\n')
    const crlfCrlf = remaining.indexOf('\r\n\r\n')
    const nextBreak = [lfLf, crlfCrlf].filter(index => index >= 0).sort((a, b) => a - b)[0]
    if (nextBreak === undefined) return remaining

    const separatorLength = remaining.startsWith('\r\n\r\n', nextBreak) ? 4 : 2
    const frame = remaining.slice(0, nextBreak)
    remaining = remaining.slice(nextBreak + separatorLength)
    const data = frame
      .split(/\r?\n/)
      .filter(line => line.startsWith('data:'))
      .map(line => line.slice(5).trimStart())
      .join('\n')
    if (data) onData(data)
  }
}

/**
 * Applies one stream connection until it ends. On `streamResyncRequired` the events after the
 * cursor are paged from `/events/replay`, so the next connection resumes after them.
 */
export async function readSessionStream({ body, cursor, apply, replayPage, stopped, received }: {
  body: ReadableStream<Uint8Array>
  /** The resume position. `apply` moves it; replay also moves it past rows the daemon skipped. */
  cursor: { current: number }
  apply: (event: ProtocolEvent) => void
  replayPage: (after: number) => Promise<Response>
  stopped: () => boolean
  received?: () => void
}): Promise<void> {
  const skipped = (error: unknown) =>
    console.warn('session event skipped', error instanceof Error ? error.name : 'unknown')
  const reader = body.getReader()
  const decoder = new TextDecoder()
  let buffer = ''
  let resync = false
  while (!stopped() && !resync) {
    const { value, done } = await reader.read()
    if (done) break
    received?.()
    buffer += decoder.decode(value, { stream: true })
    buffer = readSseMessages(buffer, (data) => {
      if (resync) return
      try {
        const event = JSON.parse(data) as ProtocolEvent
        if (event.$kind === 'streamResyncRequired') resync = true
        else apply(event)
      } catch (error) {
        skipped(error)
      }
    })
  }
  if (!resync) return
  await reader.cancel().catch(() => undefined)
  while (!stopped()) {
    const after = cursor.current
    const res = await replayPage(after)
    if (!res.ok) throw new Error(`event replay ${res.status}`)
    const page = await res.json() as { events?: ProtocolEvent[]; next?: number; complete?: boolean }
    if (stopped()) return
    received?.()
    for (const event of page.events ?? []) {
      try {
        apply(event)
      } catch (error) {
        skipped(error)
      }
    }
    cursor.current = Math.max(cursor.current, page.next ?? 0)
    if (page.complete !== false) return
    if (cursor.current <= after) throw new Error(`event replay made no progress after ${after}`)
  }
}

// Events after which more answer text belongs to a new row.
const ENDS_ANSWER = new Set(['toolCallStarted', 'toolApprovalRequested', 'sessionTurnFinished', 'runFailed', 'runInterrupted', 'persistenceFailed'])

/**
 * The rows once `ev` has touched the answer being written. The open answer is found wherever it
 * is, because notices are added under it while it is written.
 */
export function answerRows(rows: Msg[], ev: ProtocolEvent): Msg[] {
  const open = rows.findLastIndex(m => m.role === 'assistant' && m.streaming)
  if (ev.$kind === 'assistantDelta') {
    if (ev.isReasoning) return rows
    if (open < 0) return [...rows, { id: `a${ev.seq}`, role: 'assistant', text: ev.text, streaming: true }]
    return rows.map((m, i) => i === open ? { ...m, text: m.text + ev.text } : m)
  }
  if (ev.$kind === 'assistantMessageCompleted') {
    if (open >= 0) {
      return rows.map((m, i) => i === open ? { ...m, text: ev.message?.content || m.text, streaming: false } : m)
    }
    const display = messageFromProtocolEvent(ev)
    return display ? [...rows, { id: `a${ev.seq}`, ...display }] : rows
  }
  if (open < 0 || !ENDS_ANSWER.has(ev.$kind)) return rows
  return rows.map(m => m.streaming ? { ...m, streaming: false } : m)
}

// ── Context value ─────────────────────────────────────────────────────────────

export interface SessionContextValue {
  msgs: Msg[]
  online: boolean
  busy: boolean
  usage: UsageState
  model: string
  models: string[]
  setModel: (model: string) => Promise<void>
  createSession: (request: CreateSessionRequest) => Promise<void>
  /**
   * Rejects with an UnconfirmedMessageError when the daemon did not confirm the message. Sending it
   * again reuses its nonce unless the daemon did nothing with it, so the daemon takes it once.
   */
  send: (text: string, attachments?: Attachment[]) => Promise<void>
  /** The nonce of the last message the feed showed after `send` had rejected it. */
  lateNonce: string | null
  appendAssistant: (text: string, role?: Role) => void
  resolve: (toolCallId: string, approved: boolean) => Promise<void>
  clearMsgs: () => void
}

const SessionContext = createContext<SessionContextValue>({
  msgs: [],
  online: false,
  busy: false,
  usage: EMPTY_USAGE,
  model: '',
  models: [],
  setModel: async () => {},
  createSession: async () => {},
  send: async () => {},
  lateNonce: null,
  appendAssistant: () => {},
  resolve: async () => {},
  clearMsgs: () => {},
})

export function SessionProvider({ children }: { children: React.ReactNode }) {
  const { base, token, session, setSession, workspaceRoot } = useDaemon()
  const [msgs, setMsgs] = useState<Msg[]>([])
  const [online, setOnline] = useState(false)
  const [busy, setBusy] = useState(false)
  const [turnRunning, setTurnRunning] = useState(false)
  const [usage, setUsage] = useState<UsageState>(EMPTY_USAGE)
  const [model, setModelState] = useState('')
  const [models, setModels] = useState<string[]>([])
  const seq = useRef(0)
  const pendingNonces = useRef(new Map<string, { confirmed: boolean }>())
  const unconfirmed = useRef<Attempt | null>(null)
  const currentSend = useRef<object | null>(null)
  const [lateNonce, setLateNonce] = useState<string | null>(null)

  const applyEvents = useCallback((evs: ProtocolEvent[]) => {
    for (const ev of evs) {
      const cursor = streamCursorAfter(ev, seq.current)
      if (cursor === null) continue
      seq.current = cursor

      if (ev.$kind === 'assistantDelta' || ev.$kind === 'toolCallStarted' || ev.$kind === 'toolApprovalRequested' || ev.$kind === 'userMessageSubmitted') {
        setTurnRunning(true)
      } else if (ev.$kind === 'sessionTurnFinished' || ev.$kind === 'runFailed' || ev.$kind === 'runInterrupted') {
        setTurnRunning(false)
      }

      setMsgs(p => answerRows(p, ev))
      if (ev.$kind === 'assistantDelta' || ev.$kind === 'assistantMessageCompleted') continue

      if (ev.$kind === 'toolCallStarted') {
        const display = messageFromProtocolEvent(ev)
        if (display) setMsgs(p => [...p, { id: `t${ev.call.id}`, ...display }])
      } else if (ev.$kind === 'toolApprovalRequested') {
        const display = messageFromProtocolEvent(ev)
        if (display) setMsgs(p => [...p, { id: `ap${ev.call.id}`, ...display }])
      } else if (ev.$kind === 'toolApprovalResolved') {
        setMsgs(p => p.map(m => m.toolCallId === ev.toolCallId
          ? { ...m, role: 'tool' as Role, text: `${ev.approved ? '✓' : '✗'} ${m.text}` } : m))
      } else if (ev.$kind === 'runFailed') {
        const display = messageFromProtocolEvent(ev)
        if (display) setMsgs(p => [...p, { id: `e${ev.seq}`, ...display }])
      } else if (ev.$kind === 'runInterrupted') {
        const display = messageFromProtocolEvent(ev)
        if (display) setMsgs(p => [...p, { id: `i${ev.seq}`, ...display }])
      } else if (ev.$kind === 'userMessageSubmitted') {
        const pending = ev.nonce ? pendingNonces.current.get(ev.nonce) : undefined
        if (ev.nonce && ev.nonce === unconfirmed.current?.nonce) {
          if (unconfirmed.current.refused) {
            unconfirmed.current.listed = true
          } else {
            unconfirmed.current = null
            setLateNonce(ev.nonce)
          }
        }
        if (ev.nonce && pending) {
          pending.confirmed = true
          pendingNonces.current.delete(ev.nonce)
        } else {
          setMsgs(p => [...p, { id: `u${ev.seq}`, role: 'user', text: ev.text }])
        }
      } else if (ev.$kind === 'usageUpdated') {
        const u = ev as UsageUpdated
        setUsage({
          promptTokens: u.promptTokens,
          completionTokens: u.completionTokens,
          cacheReadTokens: u.cacheReadTokens ?? 0,
          cacheCreationTokens: u.cacheCreationTokens ?? 0,
          costUsd: u.costUsd,
        })
      } else {
        const display = messageFromProtocolEvent(ev)
        if (display) setMsgs(p => [...p, { id: `${ev.$kind}-${ev.seq}`, ...display }])
      }
    }
  }, [])

  useEffect(() => {
    const controller = new AbortController()
    let cancelled = false

    async function connect() {
      let delay = 1000
      while (!cancelled) {
        const attempt = new AbortController()
        const abortAttempt = () => attempt.abort()
        controller.signal.addEventListener('abort', abortAttempt)
        let stalled = false
        let deadTimer: ReturnType<typeof setTimeout> | undefined
        const armDeadBound = () => {
          if (!STREAM_REVISION_2_ENABLED) return
          if (deadTimer !== undefined) clearTimeout(deadTimer)
          deadTimer = setTimeout(() => {
            stalled = true
            attempt.abort()
          }, STREAM_DEAD_BOUND_MS)
        }
        try {
          armDeadBound()
          const res = await fetch(eventStreamUrl(base, session, seq.current), {
            headers: daemonHeaders(token),
            signal: attempt.signal,
          })
          if (!res.ok || !res.body) throw new Error(`stream ${res.status}`)
          setOnline(true)
          delay = 1000
          await readSessionStream({
            body: res.body,
            cursor: seq,
            apply: (event) => applyEvents([event]),
            replayPage: (after) => daemonFetch(`${base}/sessions/${session}/events/replay?after=${after}`, {
              headers: daemonHeaders(token),
              signal: attempt.signal,
            }),
            stopped: () => cancelled,
            received: armDeadBound,
          })
        } catch (err) {
          if (cancelled) return
          if (stalled) {
            setOnline(false)
          } else {
            if (err instanceof DOMException && err.name === 'AbortError') return
            setOnline(false)
          }
        } finally {
          if (deadTimer !== undefined) clearTimeout(deadTimer)
          controller.signal.removeEventListener('abort', abortAttempt)
        }
        if (!cancelled) {
          await new Promise(r => setTimeout(r, delay))
          delay = Math.min(delay * 2, 30_000)
        }
      }
    }

    void connect()
    return () => {
      cancelled = true
      controller.abort()
      setOnline(false)
    }
  }, [base, token, session, applyEvents])

  useEffect(() => {
    let cancelled = false
    void daemonFetch(`${base}/settings/orchestration`, {
      headers: daemonHeaders(token),
    })
      .then((res) => res.ok ? res.json() : undefined)
      .then((settings) => {
        if (cancelled || !settings) return
        const modelIds = Array.isArray(settings.models)
          ? settings.models
              .map((entry: { id?: unknown }) => entry.id)
              .filter((id: unknown): id is string => typeof id === 'string' && id.length > 0)
          : []
        setModels(modelIds)
        if (typeof settings.primaryOrchestratorModelId === 'string') {
          setModelState((current) => current || settings.primaryOrchestratorModelId)
        }
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [base, token])

  const send = useCallback(async (text: string, attachments?: Attachment[]) => {
    if (!hasOutgoingPayload(text, attachments?.length ?? 0) || busy || turnRunning) return
    setBusy(true)
    const content = JSON.stringify([text, attachments ?? []])
    const last = unconfirmed.current
    const repeated = last?.session === session && last.content === content ? last : null
    const nonce = repeated?.nonce ?? crypto.randomUUID()
    unconfirmed.current = null
    const pending = { confirmed: repeated?.listed ?? false }
    currentSend.current = pending
    if (!pending.confirmed) {
      pendingNonces.current.set(nonce, pending)
      setMsgs(p => [...p, { id: `u${Date.now()}`, role: 'user', text, nonce, attachments }])
    }
    let answered = false
    let refused = false
    let retryIsNew = false
    try {
      const res = await daemonFetch(`${base}/sessions/${session}/messages`, {
        method: 'POST',
        headers: daemonHeaders(token),
        body: JSON.stringify(buildSessionMessageBody(text, nonce, attachments, workspaceRoot)),
      })
      answered = true
      if (!res.ok) {
        const refusal = await res.json().catch(() => null)
        refused = refusal?.code !== 'idempotency_outcome_pending'
        retryIsNew = refusal?.code === 'idempotency_key_conflict' || (!repeated && refusal?.effectState === 'none')
        throw new Error(`the daemon answered ${res.status}`)
      }
    } catch (error) {
      // The feed may have confirmed the message before its answer was lost; then it was sent.
      if (pending.confirmed && !answered && !repeated?.listed) return
      if (currentSend.current === pending && !retryIsNew) {
        unconfirmed.current = { session, content, nonce, listed: pending.confirmed, refused }
      }
      if (!pending.confirmed) {
        pendingNonces.current.delete(nonce)
        setMsgs(p => p.filter(m => m.nonce !== nonce))
      }
      throw new UnconfirmedMessageError(error instanceof Error ? error.message : String(error), nonce)
    } finally {
      if (currentSend.current === pending) setBusy(false)
    }
  }, [base, token, session, busy, turnRunning, workspaceRoot])

  const resolve = useCallback(async (toolCallId: string, approved: boolean) => {
    await daemonFetch(`${base}/sessions/${session}/tool-approval`, {
      method: 'POST',
      headers: daemonHeaders(token),
      body: JSON.stringify({ toolCallId, approved }),
    })
  }, [base, token, session])

  const clearMsgs = useCallback(() => setMsgs([]), [])
  const appendAssistant = useCallback((text: string, role: Role = 'assistant') => {
    setMsgs(p => [...p, { id: `local-${Date.now()}`, role, text }])
  }, [])

  const setModel = useCallback(async (newModel: string) => {
    setModelState(newModel)
    await daemonFetch(`${base}/sessions/${session}`, {
      method: 'PATCH',
      headers: daemonHeaders(token),
      body: JSON.stringify({ model: newModel }),
    })
  }, [base, token, session])

  const createSession = useCallback(async (request: CreateSessionRequest) => {
    const workspaceRoot = request.workspaceRoot.trim()
    if (!workspaceRoot) throw new Error('workspace required')
    const res = await daemonFetch(`${base}/sessions`, {
      method: 'POST',
      headers: daemonHeaders(token),
      body: JSON.stringify({
        workspaceRoot,
        title: request.title?.trim() || workspaceRoot.split(/[\\/]/).filter(Boolean).at(-1) || 'remote session',
        model: request.model?.trim() || undefined,
        allowedTools: request.allowedTools?.length ? request.allowedTools : undefined,
        disallowedTools: request.disallowedTools?.length ? request.disallowedTools : undefined,
        executionBackend: request.executionBackend?.trim() || undefined,
        effort: request.effort,
        thinkingBudgetTokens: request.thinkingBudgetTokens,
        disableThinking: request.disableThinking,
      }),
    })
    if (!res.ok) throw new Error(`create session failed: ${res.status}`)
    const row = await res.json() as SessionRow
    seq.current = 0
    pendingNonces.current.clear()
    unconfirmed.current = null
    currentSend.current = null
    setMsgs([])
    setOnline(false)
    setBusy(false)
    setTurnRunning(false)
    setUsage(EMPTY_USAGE)
    setModelState(row.model || request.model || '')
    setSession(row.id)
  }, [base, token, setSession])

  return (
    <SessionContext.Provider value={{ msgs, online, busy: busy || turnRunning, usage, model, models, setModel, createSession, send, lateNonce, appendAssistant, resolve, clearMsgs }}>
      {children}
    </SessionContext.Provider>
  )
}

export function useSession(): SessionContextValue {
  return useContext(SessionContext)
}
