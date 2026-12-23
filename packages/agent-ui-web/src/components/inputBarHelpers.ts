import type { Attachment } from '../contexts/SessionContext.js'

export interface CommandInfo { name: string; description: string; usage: string }
export interface CommandResult {
  success: boolean
  output: string
  action:
    | 'none'
    | 'clear_chat'
    | 'compact_context'
    | 'list_sessions'
    | 'submit_message'
    | 'conduct_goal'
    | { none: null }
    | { clear_chat: null }
    | { compact_context: null }
    | { switch_session: string }
    | { list_sessions: null }
    | { submit_message: string }
    | { conduct_goal: string }
}

export function commandActionKind(action: CommandResult['action']) {
  return typeof action === 'string' ? action : Object.keys(action)[0] ?? 'none'
}

// ── Image helpers ─────────────────────────────────────────────────────────────

export const ACCEPTED_TYPES = ['image/png', 'image/jpeg', 'image/gif', 'image/webp']

export async function fileToAttachment(file: File): Promise<Attachment | null> {
  if (!ACCEPTED_TYPES.includes(file.type)) return null
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => {
      const dataUrl = reader.result as string
      const base64 = dataUrl.split(',')[1]
      resolve({ type: 'image', data: base64, mimeType: file.type })
    }
    reader.onerror = reject
    reader.readAsDataURL(file)
  })
}
