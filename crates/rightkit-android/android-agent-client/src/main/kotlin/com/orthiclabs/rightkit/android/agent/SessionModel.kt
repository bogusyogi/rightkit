package com.orthiclabs.rightkit.android.agent

import java.util.concurrent.atomic.AtomicBoolean

/** Wording for a failure that carries no message of its own. */
data class SessionMessages(
    val connectionEnded: String,
    val messageNotSent: String,
    val decisionNotSent: String,
)

enum class SessionStatus { READ_ONLY, WORKING, IDLE }

data class SessionState(
    val readOnly: Boolean,
    val rows: List<TranscriptRow> = emptyList(),
    val running: Boolean = false,
    val message: String? = null,
    val draft: String = "",
) {
    val status: SessionStatus
        get() = when {
            readOnly -> SessionStatus.READ_ONLY
            running -> SessionStatus.WORKING
            else -> SessionStatus.IDLE
        }

    val canSend: Boolean get() = draft.isNotBlank()
}

/** One open session: its live transcript, and send, steer, stop and approval decisions. */
class SessionModel(
    private val client: DaemonClient,
    private val cache: OfflineCache,
    private val computerId: String,
    private val sessionId: String,
    readOnly: Boolean,
    private val messages: SessionMessages,
) : StateHolder<SessionState>(SessionState(readOnly)) {
    private var stop = AtomicBoolean(false)
    private var worker: Thread? = null

    /** Follows the transcript until [close]. */
    fun follow() {
        close()
        val stopped = AtomicBoolean(false)
        stop = stopped
        val readOnly = state.readOnly
        worker = Background.worker("rightkit-agent-session") {
            try {
                followTranscript(client, cache, computerId, sessionId, readOnly, stopped::get) { snapshot, isRunning ->
                    Background.onMain { update { it.copy(rows = snapshot, running = isRunning) } }
                }
            } catch (error: Exception) {
                Background.onMain { report(error.message ?: messages.connectionEnded) }
            }
        }
    }

    fun close() {
        stop.set(true)
        worker?.interrupt()
        worker = null
    }

    fun setDraft(draft: String) = update { it.copy(draft = draft) }

    /** Steers the running turn, or sends a new message; the draft is cleared once it is accepted. */
    fun send() {
        val text = state.draft.trim()
        val isSteer = state.running
        Background.run(
            work = { client.submit(sessionId, text, isSteer) },
            done = { result ->
                result.fold(
                    onSuccess = { setDraft("") },
                    onFailure = { report(it.message ?: messages.messageNotSent) },
                )
            },
        )
    }

    fun interrupt() {
        Background.run(
            work = { client.interrupt(sessionId) },
            done = { result -> result.exceptionOrNull()?.let { report(it.message) } },
        )
    }

    fun decide(row: TranscriptRow, approved: Boolean) {
        val toolCallId = row.toolCallId ?: return
        Background.run(
            work = { client.resolveToolApproval(sessionId, toolCallId, approved) },
            done = { result -> report(result.exceptionOrNull()?.let { it.message ?: messages.decisionNotSent }) },
        )
    }

    private fun report(message: String?) = update { it.copy(message = message) }
}
