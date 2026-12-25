import { useEffect, useState, type ClipboardEvent } from 'react'
import { useDaemon } from '../contexts/DaemonContext.js'
import { UnconfirmedMessageError, useSession, type Attachment } from '../contexts/SessionContext.js'
import { filesToAttachments, imageFilesFromClipboard, matchCommands, type CommandInfo } from './inputBarHelpers.js'

export interface ComposerOptions {
  /** The daemon's slash commands, read through its generated client. */
  listCommands: () => Promise<CommandInfo[]>
  /** Runs a slash command; `output` is null when there is nothing to show. */
  runCommand: (text: string) => Promise<{ success: boolean; output: string | null }>
  /** The transcript line for a command that failed or a message not confirmed, in the host's words. */
  failureText: (kind: 'command' | 'send', reason: string) => string
}

/**
 * The message box of a browser client: the daemon's commands (none when they cannot be read), the
 * draft and its images, slash command or message on submit, and a draft given back when it failed.
 */
export function useComposer({ listCommands, runCommand, failureText }: ComposerOptions) {
  const { base, token } = useDaemon()
  const { busy: sending, send, lateNonce, appendAssistant } = useSession()
  const [commandRunning, setCommandRunning] = useState(false)
  const busy = sending || commandRunning
  const [input, setInput] = useState('')
  const [palette, setPalette] = useState<CommandInfo[]>([])
  const [commands, setCommands] = useState<CommandInfo[]>([])
  const [attachments, setAttachments] = useState<Attachment[]>([])
  const [restored, setRestored] = useState<{ nonce: string; text: string; attachments: Attachment[] } | null>(null)
  const canSubmit = !busy && (input.trim() !== '' || attachments.length > 0)

  useEffect(() => {
    let cancelled = false
    listCommands()
      .then(rows => {
        if (!cancelled) setCommands(rows)
      })
      .catch(() => {
        if (!cancelled) setCommands([])
      })
    return () => { cancelled = true }
    // Read again only for another daemon or token: a host's inline function is new on every render.
  }, [base, token])

  // A message given back as unconfirmed did arrive: take it out of the box again, unless it was edited.
  if (restored && restored.nonce === lateNonce) {
    setRestored(null)
    const sameImages = attachments.length === restored.attachments.length && attachments.every((att, i) => att === restored.attachments[i])
    if (input === restored.text && sameImages) {
      setInput('')
      setAttachments([])
    }
  }

  function giveBack(text: string, atts: Attachment[], err: unknown) {
    setInput(current => current ? `${text}\n\n${current}` : text)
    setAttachments(current => [...atts, ...current])
    setRestored(err instanceof UnconfirmedMessageError ? { nonce: err.nonce, text, attachments: atts } : null)
  }

  function failed(kind: 'command' | 'send', err: unknown) {
    appendAssistant(failureText(kind, err instanceof Error ? err.message : String(err)), 'error')
  }

  function type(value: string) {
    setInput(value)
    setPalette(matchCommands(value, commands))
  }

  function pickCommand(name: string) {
    setInput(`/${name} `)
    setPalette([])
  }

  async function addFiles(files: FileList | File[]) {
    const added = await filesToAttachments(files)
    setAttachments(prev => [...prev, ...added])
  }

  function removeAttachment(idx: number) {
    setAttachments(prev => prev.filter((_, i) => i !== idx))
  }

  /** Takes a paste that holds images; any other is left to the browser. */
  async function paste(event: ClipboardEvent) {
    const files = imageFilesFromClipboard(event.clipboardData.items)
    if (!files) return
    event.preventDefault()
    await addFiles(files)
  }

  async function submit() {
    const text = input.trim()
    if (!canSubmit) return
    setInput('')
    setPalette([])
    const atts = [...attachments]
    setAttachments([])

    // A slash command takes no images; with them the text is an ordinary message.
    if (text.startsWith('/') && atts.length === 0) {
      setCommandRunning(true)
      try {
        const result = await runCommand(text)
        if (result.output) appendAssistant(result.output, result.success ? 'assistant' : 'error')
      } catch (err) {
        giveBack(text, [], err)
        failed('command', err)
      } finally {
        setCommandRunning(false)
      }
      return
    }

    try {
      await send(text, atts.length ? atts : undefined)
    } catch (err) {
      giveBack(text, atts, err)
      failed('send', err)
    }
  }

  return { input, attachments, palette, busy, canSubmit, type, pickCommand, addFiles, removeAttachment, paste, submit }
}
