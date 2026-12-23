import { useMemo, useState, createElement } from 'react'
import { safeLinkHref } from './markdownSecurity.js'
import { parseBlocks, parseInline, type InlineToken, type TableAlignment } from './markdownParser.js'

function escapeHtml(text: string): string {
  const map: Record<string, string> = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#039;' }
  return text.replace(/[&<>"']/g, c => map[c])
}

function alignmentClass(alignment: TableAlignment): string {
  if (alignment === 'center') return 'md-align-center'
  if (alignment === 'right') return 'md-align-right'
  return 'md-align-left'
}

function renderInline(tokens: InlineToken[]): React.ReactNode[] {
  return tokens.map((token, idx) => {
    switch (token.type) {
      case 'bold': return <strong key={idx}>{renderInline(parseInline(token.content))}</strong>
      case 'italic': return <em key={idx}>{renderInline(parseInline(token.content))}</em>
      case 'code': return <code key={idx} className="md-code-inline">{escapeHtml(token.content)}</code>
      case 'link': {
        const href = safeLinkHref(token.href)
        if (!href) return <span key={idx}>{escapeHtml(token.content)}</span>
        return <a key={idx} className="md-link" href={href} target="_blank" rel="noreferrer">{escapeHtml(token.content)}</a>
      }
      case 'text': return escapeHtml(token.content)
      default: return null
    }
  })
}

function CodeBlock({ code, lang }: { code: string; lang: string }) {
  const [copied, setCopied] = useState(false)
  return (
    <div className="md-code-block">
      <div className="md-code-header">
        <span>{lang || 'code'}</span>
        <button
          className="md-code-copy"
          onClick={() => { navigator.clipboard.writeText(code); setCopied(true); setTimeout(() => setCopied(false), 2000) }}
        >
          {copied ? 'Copied!' : 'Copy'}
        </button>
      </div>
      <pre className="md-code-body">
        <code>{escapeHtml(code)}</code>
      </pre>
    </div>
  )
}

export function Markdown({ text }: { text: string }) {
  const blocks = useMemo(() => parseBlocks(text), [text])
  return (
    <div className="md md-block">
      {blocks.map((block, idx) => {
        switch (block.type) {
          case 'code': return <CodeBlock key={idx} code={block.content} lang={block.lang || ''} />
          case 'heading': return createElement(`h${block.level}` as 'h1', { key: idx, className: `md md-h${block.level}` }, renderInline(parseInline(block.content)))
          case 'blockquote': return <blockquote key={idx} className="md">{renderInline(parseInline(block.content))}</blockquote>
          case 'list': {
            const items = block.content.split('\n').filter(l => l.trim())
            const ListTag = block.ordered ? 'ol' : 'ul'
            return <ListTag key={idx} className="md">{items.map((item, ii) => <li key={ii}>{renderInline(parseInline(item))}</li>)}</ListTag>
          }
          case 'table': {
            const table = block.table
            if (!table) return null
            return (
              <div key={idx} className="md-table-wrap">
                <table className="md-table">
                  <thead>
                    <tr>
                      {table.headers.map((header, headerIdx) => (
                        <th key={`${headerIdx}-${header}`} className={alignmentClass(table.alignments[headerIdx])}>
                          {renderInline(parseInline(header))}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {table.rows.map((row, rowIdx) => (
                      <tr key={`${rowIdx}-${row.join('|')}`}>
                        {row.map((cell, cellIdx) => (
                          <td key={`${rowIdx}-${cellIdx}-${cell}`} className={alignmentClass(table.alignments[cellIdx])}>
                            {renderInline(parseInline(cell))}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )
          }
          case 'paragraph': return <p key={idx} className="md">{renderInline(parseInline(block.content))}</p>
          default: return null
        }
      })}
    </div>
  )
}
