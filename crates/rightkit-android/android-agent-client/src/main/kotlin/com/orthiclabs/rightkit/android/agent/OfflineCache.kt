package com.orthiclabs.rightkit.android.agent

import android.content.Context
import java.io.File
import org.json.JSONArray

/** Session lists and transcripts kept for reading offline, under the host's [directory]. */
class OfflineCache(context: Context, directory: String) {
    private val root = File(context.applicationContext.filesDir, directory).apply { mkdirs() }

    fun saveSessions(computerId: String, sessions: List<SessionSummary>) {
        val rows = JSONArray()
        sessions.forEach { rows.put(it.toJson()) }
        write(file("$computerId.sessions.json"), rows)
    }

    fun loadSessions(computerId: String): List<SessionSummary>? = try {
        read(file("$computerId.sessions.json"))?.let { SessionSummary.listFromJson(it) }
    } catch (error: Exception) {
        null
    }

    fun saveTranscript(computerId: String, sessionId: String, events: JSONArray) {
        write(file("$computerId.$sessionId.events.json"), events)
    }

    fun loadTranscript(computerId: String, sessionId: String): JSONArray? =
        read(file("$computerId.$sessionId.events.json"))

    private fun file(name: String): File = File(root, name.replace(Regex("[^A-Za-z0-9._-]"), "_"))

    private fun write(target: File, rows: JSONArray) {
        try {
            target.writeText(rows.toString(), Charsets.UTF_8)
        } catch (error: Exception) {
        }
    }

    private fun read(target: File): JSONArray? = try {
        if (target.isFile) JSONArray(target.readText(Charsets.UTF_8)) else null
    } catch (error: Exception) {
        null
    }
}
