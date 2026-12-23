export interface DiffLine {
  type: 'add' | 'remove' | 'context' | 'header'
  content: string
  beforeNum?: number
  afterNum?: number
}

export function parseDiff(patch: string): DiffLine[] {
  const lines: DiffLine[] = []
  let beforeLine = 0
  let afterLine = 0

  for (const raw of patch.split('\n')) {
    if (raw.startsWith('---') || raw.startsWith('+++')) {
      lines.push({ type: 'header', content: raw })
      continue
    }
    if (raw.startsWith('@@')) {
      const m = raw.match(/@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/)
      if (m) {
        beforeLine = parseInt(m[1], 10)
        afterLine = parseInt(m[2], 10)
      }
      lines.push({ type: 'header', content: raw })
      continue
    }
    if (raw.startsWith('+')) {
      lines.push({ type: 'add', content: raw.slice(1), afterNum: afterLine++ })
    } else if (raw.startsWith('-')) {
      lines.push({ type: 'remove', content: raw.slice(1), beforeNum: beforeLine++ })
    } else {
      lines.push({ type: 'context', content: raw.startsWith(' ') ? raw.slice(1) : raw, beforeNum: beforeLine++, afterNum: afterLine++ })
    }
  }
  return lines
}

export const COLLAPSE_THRESHOLD = 50
export const INITIAL_SHOW = 10
