package com.orthiclabs.rightkit.android.agent

import org.json.JSONArray
import org.json.JSONObject

/** The session list, read from the daemon or, when it cannot be reached, from the cache. */
data class SessionListing(
    val sessions: List<SessionSummary>,
    val offline: Boolean,
    val failure: Throwable?,
)

/** Blocks; call off the main thread. */
fun loadSessionListing(client: DaemonClient, cache: OfflineCache, computerId: String): SessionListing =
    runCatching { client.listSessions() }.fold(
        onSuccess = { sessions ->
            cache.saveSessions(computerId, sessions)
            SessionListing(sessions, offline = false, failure = null)
        },
        onFailure = { error ->
            SessionListing(cache.loadSessions(computerId).orEmpty(), offline = true, failure = error)
        },
    )

/**
 * One session's transcript: the history (or, read only, the cached copy), then the live events.
 * Blocks until [shouldStop] or the stream ends; call off the main thread.
 */
fun followTranscript(
    client: DaemonClient,
    cache: OfflineCache,
    computerId: String,
    sessionId: String,
    readOnly: Boolean,
    shouldStop: () -> Boolean,
    publish: (rows: List<TranscriptRow>, turnRunning: Boolean) -> Unit,
) {
    val reducer = TranscriptReducer()
    if (readOnly) {
        reducer.apply((cache.loadTranscript(computerId, sessionId) ?: JSONArray()).objects())
    } else {
        val history = client.eventHistory(sessionId)
        cache.saveTranscript(computerId, sessionId, history)
        reducer.apply(history.objects())
    }
    publish(reducer.snapshot(), reducer.turnRunning)
    if (!readOnly) {
        client.streamEvents(sessionId, reducer.cursor, shouldStop) { event ->
            reducer.apply(listOf(event))
            publish(reducer.snapshot(), reducer.turnRunning)
        }
    }
}

private fun JSONArray.objects(): List<JSONObject> = (0 until length()).map { getJSONObject(it) }
