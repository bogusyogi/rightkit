import type { Attachment, Msg } from '../contexts/SessionContext.js'
import { looksLikeDiff } from './diffUtils.js'

export type MessageBody = 'markdown' | 'diff' | 'text'

/**
 * What a message's text is drawn as. A finished answer is markdown unless it is a diff; a tool
 * result is a diff or plain text; anything else, an answer still being written included, is plain.
 */
export function messageBody({ role, streaming, text }: Pick<Msg, 'role' | 'streaming' | 'text'>): MessageBody {
  if (role === 'assistant' && !streaming) return looksLikeDiff(text) ? 'diff' : 'markdown'
  return role === 'tool' && looksLikeDiff(text) ? 'diff' : 'text'
}

/** The tool call an approval message can still answer. */
export function approvalToolCallId({ role, toolCallId }: Pick<Msg, 'role' | 'toolCallId'>): string | undefined {
  return role === 'approval' && toolCallId ? toolCallId : undefined
}

/** The data URL of an image attachment; nothing for any other kind. */
export function imageSource({ type, mimeType, data }: Attachment): string | undefined {
  return type === 'image' ? `data:${mimeType};base64,${data}` : undefined
}
