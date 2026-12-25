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

/** The lines to draw. A long diff shows its first lines until it is expanded. */
export function visibleDiffLines(lines: DiffLine[], expanded: boolean): { lines: DiffLine[]; collapsible: boolean; hiddenCount: number } {
  const collapsible = lines.length > COLLAPSE_THRESHOLD
  const visible = collapsible && !expanded ? lines.slice(0, INITIAL_SHOW) : lines
  return { lines: visible, collapsible, hiddenCount: lines.length - visible.length }
}

/** An added line is numbered in the new file, every other line in the old one; a header has no number. */
export function gutterNumber(line: DiffLine): number | undefined {
  return line.type === 'add' ? line.afterNum : line.beforeNum
}

/** The mark in front of a line: `+` added, `-` removed, else a space. */
export function diffLineMarker(type: DiffLine['type']): '+' | '-' | ' ' {
  if (type === 'add') return '+'
  return type === 'remove' ? '-' : ' '
}
