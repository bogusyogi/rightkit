import type { Attachment } from '../contexts/SessionContext.js'

export interface CommandInfo { name: string; description: string; usage: string }

/** Commands to offer while the first word of the text is a command name being typed. */
export function matchCommands<T extends { name: string }>(text: string, commands: readonly T[], limit = 8): T[] {
  if (!text.startsWith('/') || text.includes(' ')) return []
  const typed = text.slice(1).toLowerCase()
  return commands.filter(command => command.name.toLowerCase().startsWith(typed)).slice(0, limit)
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

/** Attachments for the accepted images among the files; a file that is not one, or cannot be read, is left out. */
export async function filesToAttachments(files: ArrayLike<File>): Promise<Attachment[]> {
  const results = await Promise.all(Array.from(files, file => fileToAttachment(file).catch(() => null)))
  return results.filter((attachment): attachment is Attachment => attachment !== null)
}

/** Accepted images in a paste; null when it has none, so the host leaves the paste to the browser. */
export function imageFilesFromClipboard(items: ArrayLike<Pick<DataTransferItem, 'type' | 'getAsFile'>>): File[] | null {
  const images = Array.from(items).filter(item => ACCEPTED_TYPES.includes(item.type))
  if (images.length === 0) return null
  return images.map(item => item.getAsFile()).filter((file): file is File => file !== null)
}
