import { Markdown } from '../Markdown.js'
import { DiffView } from './DiffView.js'
import { looksLikeDiff } from './diffUtils.js'
import { useSession, type Msg, type Role } from '../contexts/SessionContext.js'
import { hostAppName } from "../appName.js";
import { useTranscriptWindow } from './useTranscriptWindow.js'

// ── Message bubble ────────────────────────────────────────────────────────────

function lbl(r: Role) {
  return { user: 'You', assistant: hostAppName(), tool: '⚙', approval: '⚠', error: '!' }[r]
}

interface BubbleProps {
  msg: Msg
  highlighted: boolean
  currentMatch: boolean
  onResolve: (id: string, approved: boolean) => void
}

function Bubble({ msg, highlighted, currentMatch, onResolve }: BubbleProps) {
  const outline = currentMatch
    ? '2px solid var(--accent)'
    : highlighted
    ? '2px solid var(--accent)'
    : 'none'
  const opacity = highlighted && !currentMatch ? 0.6 : 1

  return (
    <div
      data-msg-id={msg.id}
      className={`bubble ${msg.role}${msg.streaming ? ' streaming' : ''}`}
      style={{ outline, outlineOffset: '-1px', opacity }}
    >
      <span className="lbl">{lbl(msg.role)}</span>
      <span className="body">
        {msg.role === 'assistant' && !msg.streaming ? (
          looksLikeDiff(msg.text) ? <DiffView patch={msg.text} /> : <Markdown text={msg.text} />
        ) : msg.role === 'tool' && looksLikeDiff(msg.text) ? (
          <DiffView patch={msg.text} />
        ) : (
          msg.text
        )}
        {msg.attachments?.map((att, i) =>
          att.type === 'image' ? (
            <img
              key={i}
              src={`data:${att.mimeType};base64,${att.data}`}
              alt="attachment"
              style={{ maxWidth: '240px', maxHeight: '180px', borderRadius: '6px', marginTop: '8px', display: 'block' }}
            />
          ) : null
        )}
      </span>
      {msg.role === 'approval' && msg.toolCallId && (
        <span className="btns">
          <button onClick={() => onResolve(msg.toolCallId!, true)}>Allow</button>
          <button onClick={() => onResolve(msg.toolCallId!, false)}>Deny</button>
        </span>
      )}
    </div>
  )
}

// ── Panel ─────────────────────────────────────────────────────────────────────

interface TranscriptPanelProps {
  searchQuery?: string
  currentMatchIndex?: number
  matchingIds?: string[]
}

export function TranscriptPanel({ searchQuery = '', currentMatchIndex = 0, matchingIds = [] }: TranscriptPanelProps) {
  const { msgs, resolve } = useSession()
  const { containerRef, onScroll, registerRow, rows, offsetTop, totalHeight } = useTranscriptWindow({
    msgs,
    searchQuery,
    currentMatchIndex,
    matchingIds,
  })

  return (
    <div
      ref={containerRef}
      className="feed"
      onScroll={onScroll}
      style={{ position: 'relative' }}
    >
      {msgs.length === 0 && <div className="empty">Send a message to start.</div>}
      <div style={{ height: totalHeight, position: 'relative', width: '100%' }}>
        <div style={{ position: 'absolute', top: offsetTop, left: 0, right: 0 }}>
          {rows.map(({ msg, highlighted, currentMatch }) => (
            <div key={msg.id} ref={registerRow(msg.id)}>
              <Bubble
                msg={msg}
                highlighted={highlighted}
                currentMatch={currentMatch}
                onResolve={resolve}
              />
            </div>
          ))}
        </div>
      </div>
    </div>
  )
}
