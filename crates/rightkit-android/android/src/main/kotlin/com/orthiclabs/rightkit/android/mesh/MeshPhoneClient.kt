package com.orthiclabs.rightkit.android.mesh

import java.time.Instant
import java.util.UUID
import kotlinx.coroutines.delay
import org.json.JSONArray
import org.json.JSONObject

/** One chat as a paired computer reports it. [busy] is true while the chat's state says it is working. */
public data class ChatRow(
    public val chat: String,
    public val name: String,
    public val kind: String,
    public val busy: Boolean,
    public val updatedMs: Long,
)

/** One turn of a chat. [id] is derived from the chat, the position and the raw stamp. */
public data class ChatTurn(
    public val id: String,
    public val fromUser: Boolean,
    public val text: String,
    public val dateMs: Long,
)

/**
 * The phone side of the paired-computer protocol over one ALPN: a JSON envelope per call, the
 * reachability of each paired peer, and the retry policy for sends.
 *
 * The host passes the protocol ALPN, the three answers it shows the user, the client message id prefix
 * and a callback for a pairing the computer had approved but that could not be resumed.
 */
public class MeshPhoneClient(
    private val link: MeshLink,
    private val phoneAlpn: String,
    private val notPairedMessage: String,
    private val malformedAnswerMessage: String,
    private val refusedMessage: String,
    private val clientMessagePrefix: String,
    private val onResumeError: (MeshLinkException) -> Unit,
) {
    private val reachable = mutableMapOf<String, Boolean>()

    public suspend fun peerList(): PeerList {
        val found = link.peerList()
        found.resumeError?.let { onResumeError(it) }
        return found
    }

    /** Null when no call to this peer has been made since it was paired or last forgotten. */
    public fun isReachable(peerId: String): Boolean? = synchronized(reachable) { reachable[peerId] }

    public fun markReachable(peerId: String, value: Boolean) {
        synchronized(reachable) { reachable[peerId] = value }
    }

    public fun forget(peerId: String) {
        synchronized(reachable) { reachable.remove(peerId) }
    }

    /** One envelope call. Throws [MeshLinkException] for a missing pairing, transport failure, or a refusal. */
    public suspend fun call(peerId: String, method: String, params: JSONObject, timeoutSecs: Int): JSONObject {
        val found = peerList().peers.firstOrNull { it.id == peerId }
            ?: throw MeshLinkException("not_paired", notPairedMessage)
        val line = (JSONObject().put("method", method).put("params", params).toString() + "\n").toByteArray()
        val answer = try {
            link.request(found, phoneAlpn, line, timeoutSecs)
        } catch (e: MeshLinkException) {
            markReachable(peerId, false)
            throw e
        }
        markReachable(peerId, true)
        val envelope = try {
            JSONObject(String(answer, Charsets.UTF_8))
        } catch (_: Exception) {
            throw MeshLinkException("malformed", malformedAnswerMessage)
        }
        if (envelope.optBoolean("ok", false)) return envelope.optJSONObject("result") ?: JSONObject()
        throw MeshLinkException(
            envelope.optString("code", "failed"),
            envelope.optString("message", refusedMessage),
            envelope.optBoolean("retryable", false),
        )
    }

    public suspend fun chats(peerId: String): List<ChatRow> {
        val rows = call(peerId, "chat.list", JSONObject(), 30).getJSONArray("chats")
        return List(rows.length()) { i ->
            val row = rows.getJSONObject(i)
            val state = "${row.optString("state")} ${row.optString("liveness")}".lowercase()
            ChatRow(
                chat = row.getString("chat"),
                name = row.optString("name"),
                kind = row.optString("kind"),
                busy = BUSY.any { state.contains(it) },
                updatedMs = row.optLong("updatedMs", 0),
            )
        }
    }

    public suspend fun turns(peerId: String, chat: String, limit: Int): List<ChatTurn> {
        val params = JSONObject().put("chat", chat).put("limit", limit.coerceIn(1, 50))
        val turns: JSONArray = call(peerId, "chat.read", params, 30).getJSONArray("turns")
        return List(turns.length()) { i ->
            val turn = turns.getJSONObject(i)
            val stamp = turn.opt("ts")
            ChatTurn(
                id = "$chat#$i#${stamp ?: ""}",
                fromUser = turn.optString("role") == "user",
                text = turn.optString("text"),
                dateMs = stampMs(stamp) ?: System.currentTimeMillis(),
            )
        }
    }

    /**
     * Sends [text] to [chat] and returns the computer's state word for it. A retryable failure is
     * tried again twice, two seconds apart, except a timed-out ask.
     */
    public suspend fun send(peerId: String, chat: String, text: String): String {
        val params = JSONObject()
            .put("chat", chat)
            .put("text", text)
            .put("clientMsgId", clientMessagePrefix + UUID.randomUUID().toString().replace("-", ""))
        var attempt = 0
        while (true) {
            try {
                return call(peerId, "chat.send", params, 90).optString("state")
            } catch (e: MeshLinkException) {
                if (e.retryable && e.code != "ask_timeout" && attempt < 2) {
                    attempt += 1
                    delay(2_000)
                } else {
                    throw e
                }
            }
        }
    }

    public companion object {
        private val BUSY = listOf("busy", "working", "running", "thinking")

        /** Epoch seconds or milliseconds as a number, or an ISO-8601 instant as text; null otherwise. */
        public fun stampMs(stamp: Any?): Long? = when (stamp) {
            is Number -> stamp.toDouble().let { if (it > 1e11) it.toLong() else (it * 1000).toLong() }
            is String -> runCatching { Instant.parse(stamp).toEpochMilli() }.getOrNull()
            else -> null
        }
    }
}
