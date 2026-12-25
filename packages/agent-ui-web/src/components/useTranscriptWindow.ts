import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import type { Msg } from '../contexts/SessionContext.js'

export const ESTIMATED_HEIGHT = 80
export const BUFFER_PX = 200

export interface VirtualState {
  startIdx: number
  endIdx: number
  offsetTop: number
  totalHeight: number
}

export function computeWindow(
  scrollTop: number,
  viewportHeight: number,
  heights: number[],
): VirtualState {
  const total = heights.length
  const totalHeight = heights.reduce((a, b) => a + b, 0)
  let offsetTop = 0
  let startIdx = 0
  let cumulative = 0

  for (let i = 0; i < total; i++) {
    if (cumulative + heights[i] >= scrollTop - BUFFER_PX) {
      startIdx = i
      offsetTop = cumulative
      break
    }
    cumulative += heights[i]
    if (i === total - 1) {
      startIdx = total
      offsetTop = cumulative
    }
  }

  let endIdx = startIdx
  let visible = offsetTop
  while (endIdx < total && visible < scrollTop + viewportHeight + BUFFER_PX) {
    visible += heights[endIdx]
    endIdx++
  }

  return { startIdx, endIdx: Math.min(endIdx, total), offsetTop, totalHeight }
}

function matchesQuery(msg: Msg, query: string): boolean {
  return query !== '' && msg.text.toLowerCase().includes(query.toLowerCase())
}

export function matchingMessageIds(msgs: Msg[], query: string): string[] {
  return msgs.filter(msg => matchesQuery(msg, query)).map(msg => msg.id)
}

/** The match `step` places on from `index`, wrapping at both ends; 0 when nothing matches. */
export function stepMatch(index: number, count: number, step: 1 | -1): number {
  return count === 0 ? 0 : (index + step + count) % count
}

// Search over a transcript; pass the result to useTranscriptWindow. A new query starts at its first match.
export function useTranscriptSearch(msgs: Msg[]) {
  const [searchQuery, setQuery] = useState('')
  const [currentMatchIndex, setIndex] = useState(0)
  const matchingIds = matchingMessageIds(msgs, searchQuery)
  function setSearchQuery(query: string) {
    setQuery(query)
    setIndex(0)
  }
  function step(by: 1 | -1) {
    setIndex(index => stepMatch(index, matchingIds.length, by))
  }
  return {
    searchQuery,
    setSearchQuery,
    currentMatchIndex,
    matchingIds,
    previousMatch: () => step(-1),
    nextMatch: () => step(1),
  }
}

export interface TranscriptRow {
  msg: Msg
  highlighted: boolean
  currentMatch: boolean
}

export interface UseTranscriptWindowOptions {
  msgs: Msg[]
  searchQuery: string
  currentMatchIndex: number
  matchingIds: string[]
}

// Virtual window over a transcript: height estimates, measured row heights,
// scroll-to-bottom while following the feed, and search match flags.
export function useTranscriptWindow({ msgs, searchQuery, currentMatchIndex, matchingIds }: UseTranscriptWindowOptions) {
  const containerRef = useRef<HTMLDivElement>(null)
  const heightMapRef = useRef<number[]>([])
  const rowRefs = useRef<Map<string, HTMLDivElement>>(new Map())
  const atBottomRef = useRef(true)
  const [virtual, setVirtual] = useState<VirtualState>({ startIdx: 0, endIdx: msgs.length, offsetTop: 0, totalHeight: 0 })

  function recompute() {
    const el = containerRef.current
    if (!el) return
    setVirtual(computeWindow(el.scrollTop, el.clientHeight, [...heightMapRef.current]))
  }

  // Keep heightMap sized to msgs
  useLayoutEffect(() => {
    while (heightMapRef.current.length < msgs.length) {
      heightMapRef.current.push(ESTIMATED_HEIGHT)
    }
    heightMapRef.current.length = msgs.length
  }, [msgs.length])

  // Measure rendered rows and update height estimates
  useLayoutEffect(() => {
    let changed = false
    for (const [id, el] of rowRefs.current) {
      const idx = msgs.findIndex(m => m.id === id)
      if (idx === -1) continue
      const h = el.getBoundingClientRect().height
      if (h > 0 && heightMapRef.current[idx] !== h) {
        heightMapRef.current[idx] = h
        changed = true
      }
    }
    if (changed) recompute()
  })

  // Recompute on scroll
  function onScroll() {
    const el = containerRef.current
    if (!el) return
    const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 40
    atBottomRef.current = atBottom
    recompute()
  }

  // Snap to bottom on new messages if we were at the bottom
  useEffect(() => {
    const el = containerRef.current
    if (!el || !atBottomRef.current) return
    el.scrollTop = el.scrollHeight
  }, [msgs.length])

  // Scroll to current search match
  useEffect(() => {
    if (!searchQuery || !matchingIds.length) return
    const id = matchingIds[currentMatchIndex]
    const el = document.querySelector(`[data-msg-id="${id}"]`)
    if (el) el.scrollIntoView({ behavior: 'smooth', block: 'center' })
  }, [currentMatchIndex, searchQuery, matchingIds])

  const { startIdx, endIdx, offsetTop, totalHeight } = virtual
  const rows: TranscriptRow[] = msgs.slice(startIdx, endIdx).map(m => {
    const isMatch = matchesQuery(m, searchQuery)
    const isCurrent = isMatch && matchingIds[currentMatchIndex] === m.id
    return { msg: m, highlighted: isMatch, currentMatch: isCurrent }
  })

  function registerRow(id: string) {
    return (el: HTMLDivElement | null) => {
      if (el) rowRefs.current.set(id, el)
      else rowRefs.current.delete(id)
    }
  }

  return { containerRef, onScroll, registerRow, rows, offsetTop, totalHeight }
}
