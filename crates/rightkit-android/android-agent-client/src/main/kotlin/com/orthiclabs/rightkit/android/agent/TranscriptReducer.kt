package com.orthiclabs.rightkit.android.agent

import org.json.JSONObject

data class TranscriptRow(
    val id: String,
    val kind: Kind,
    val text: String,
    val pending: Boolean = false,
    val toolCallId: String? = null,
) {
    enum class Kind { USER, ASSISTANT, TOOL, APPROVAL, QUESTION, NOTE, ERROR }

    /** An approval request nobody has answered yet. */
    val awaitsDecision: Boolean get() = kind == Kind.APPROVAL && pending
}

/** Kinds the daemon never stores. */
private val LIVE_ONLY_KINDS = setOf("assistantDelta", "toolOutputDelta", "toolArgumentsPartial", "persistenceFailed")

class TranscriptReducer(
    private val runFailed: String = "Run failed",
    private val runInterrupted: String = "Run interrupted",
) {
    private val rows = mutableListOf<TranscriptRow>()
    var cursor: Long = 0L
        private set
    var turnRunning: Boolean = false
        private set

    fun snapshot(): List<TranscriptRow> = rows.toList()

    fun apply(events: Iterable<JSONObject>) {
        for (event in events) {
            val kind = event.optString("\$kind")
            val seq = event.optLong("seq", cursor)
            if (kind == "streamResyncRequired") continue
            // A live event carries the number of the newest stored one: not a repeat, not a position.
            if (kind !in LIVE_ONLY_KINDS) {
                if (seq <= cursor) continue
                cursor = seq
            }
            applyOne(kind, seq, event)
        }
    }

    private fun applyOne(kind: String, seq: Long, event: JSONObject) {
        when (kind) {
            "assistantDelta" -> {
                turnRunning = true
                if (event.optBoolean("isReasoning", false)) return
                val delta = event.optString("text", "")
                val last = rows.lastOrNull()
                if (last != null && last.kind == TranscriptRow.Kind.ASSISTANT && last.pending) {
                    rows[rows.lastIndex] = last.copy(text = last.text + delta)
                } else {
                    rows += TranscriptRow("a$seq", TranscriptRow.Kind.ASSISTANT, delta, pending = true)
                }
            }
            "assistantMessageCompleted" -> {
                val text = event.optString("text").ifEmpty { event.optJSONObject("message")?.optString("content").orEmpty() }
                val last = rows.lastOrNull()
                if (last != null && last.kind == TranscriptRow.Kind.ASSISTANT && last.pending) {
                    rows[rows.lastIndex] = last.copy(text = text.ifEmpty { last.text }, pending = false)
                } else {
                    rows += TranscriptRow("a$seq", TranscriptRow.Kind.ASSISTANT, text)
                }
            }
            "toolCallStarted" -> {
                turnRunning = true
                event.optJSONObject("call")?.let { call ->
                    rows += TranscriptRow(
                        id = "t${call.optString("id")}",
                        kind = TranscriptRow.Kind.TOOL,
                        text = call.optString("name"),
                        pending = true,
                        toolCallId = call.optString("id"),
                    )
                }
            }
            "toolApprovalRequested" -> {
                turnRunning = true
                event.optJSONObject("call")?.let { call ->
                    val facts = event.optString("proposedChange", "")
                    rows += TranscriptRow(
                        id = "ap${call.optString("id")}",
                        kind = TranscriptRow.Kind.APPROVAL,
                        text = listOf(call.optString("name"), facts).filter { it.isNotEmpty() }.joinToString("\n"),
                        pending = true,
                        toolCallId = call.optString("id"),
                    )
                }
            }
            "toolApprovalResolved" -> resolve(event.optString("toolCallId"), TranscriptRow.Kind.APPROVAL)
            "toolResultAdded" -> {
                val result = event.optJSONObject("result")
                val content = result?.optString("content", "").orEmpty()
                val toolCallId = result?.optString("toolCallId").orEmpty()
                val completed = toolCallId.isNotEmpty() && completeTool(toolCallId, content)
                if (!completed) rows += TranscriptRow("r$seq", TranscriptRow.Kind.NOTE, content)
            }
            "userQuestionAnswered" -> resolve(event.optString("questionId"), TranscriptRow.Kind.QUESTION)
            "runFailed" -> {
                turnRunning = false
                val message = event.optString("error").ifEmpty { event.optString("hint", runFailed) }
                rows += TranscriptRow("e$seq", TranscriptRow.Kind.ERROR, message)
            }
            "runInterrupted" -> {
                turnRunning = false
                rows += TranscriptRow("i$seq", TranscriptRow.Kind.NOTE, event.optString("reason", runInterrupted))
            }
            "userMessageSubmitted" -> {
                turnRunning = true
                val text = event.optString("text").ifEmpty { event.optJSONObject("message")?.optString("content").orEmpty() }
                rows += TranscriptRow("u$seq", TranscriptRow.Kind.USER, text)
            }
            "persistenceFailed" -> {
                turnRunning = false
                rows += TranscriptRow("p$seq", TranscriptRow.Kind.ERROR, event.optString("reason", runFailed))
            }
            "sessionTurnFinished" -> turnRunning = false
            // Several of these share one number, so a note row for each would repeat an id.
            "usageUpdated", "toolOutputDelta", "toolArgumentsPartial" -> Unit
            else -> rows += TranscriptRow("$kind-$seq", TranscriptRow.Kind.NOTE, kind)
        }
    }

    private fun completeTool(toolCallId: String, content: String): Boolean {
        val index = rows.indexOfLast { it.kind == TranscriptRow.Kind.TOOL && it.toolCallId == toolCallId }
        if (index < 0) return false
        rows[index] = rows[index].copy(text = rows[index].text + if (content.isEmpty()) "" else "\n$content", pending = false)
        return true
    }

    private fun resolve(id: String, kind: TranscriptRow.Kind) {
        val index = rows.indexOfLast { it.kind == kind && (it.toolCallId == id || it.id.endsWith(id)) }
        if (index >= 0) rows[index] = rows[index].copy(pending = false)
    }
}
