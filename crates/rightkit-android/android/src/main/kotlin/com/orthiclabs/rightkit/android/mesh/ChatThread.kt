package com.orthiclabs.rightkit.android.mesh

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

/** What one open chat shows. */
public data class ChatThreadState(
    public val messages: List<ChatMessage> = emptyList(),
    public val draft: String = "",
    public val receipt: SendReceipt? = null,
    public val failure: String? = null,
    public val sending: Boolean = false,
) {
    public val canSend: Boolean get() = draft.isNotBlank() && !sending

    /** Why the last send failed, else its receipt in the host's words; null when there is neither. */
    public fun status(receiptWords: (SendReceipt) -> String): String? = failure ?: receipt?.let(receiptWords)

    /** Whether [status] reports a send that failed or that the computer refused. */
    public val statusIsError: Boolean get() = failure != null || receipt == SendReceipt.Refused
}

/**
 * The messages, draft and send outcome of one open chat. Use it from the main thread. [onState] is called
 * synchronously on every change, so a text field bound to [ChatThreadState.draft] is not a frame behind.
 * [notSentMessage] is shown when a send fails without a message of its own.
 */
public class ChatThread(
    private val client: MeshClient,
    private val notSentMessage: String,
    private val onState: (ChatThreadState) -> Unit,
) {
    public var state: ChatThreadState = ChatThreadState()
        private set(value) {
            field = value
            onState(value)
        }

    public fun edit(draft: String) {
        state = state.copy(draft = draft)
    }

    /** Reads the last turns of [chat]; a failed read keeps what is shown. */
    public suspend fun load(chat: ChatSummary) {
        // Read first, then copy: copying around the suspension would undo what was typed meanwhile.
        val loaded = try { client.messages(chat.peer, chat.id, TURN_LIMIT) } catch (e: Exception) { return }
        state = state.copy(messages = loaded)
    }

    /** Sends the trimmed draft in [scope]. The draft is kept when the message did not arrive or was changed meanwhile. */
    public fun send(chat: ChatSummary, scope: CoroutineScope) {
        val text = state.draft.trim()
        scope.launch {
            state = state.copy(sending = true)
            try {
                val receipt = client.send(chat.peer, chat.id, text)
                state = state.copy(receipt = receipt, failure = null)
                // Only what was sent is cleared: the field stays open while the message is on its way.
                if (!receipt.didNotArrive && state.draft.trim() == text) state = state.copy(draft = "")
                load(chat)
            } catch (e: Exception) {
                state = state.copy(receipt = null, failure = e.message ?: notSentMessage)
            } finally {
                state = state.copy(sending = false)
            }
        }
    }

    private companion object { const val TURN_LIMIT = 50 }
}
