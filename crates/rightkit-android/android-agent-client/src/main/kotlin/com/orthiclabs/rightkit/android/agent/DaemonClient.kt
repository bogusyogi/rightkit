package com.orthiclabs.rightkit.android.agent

import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import java.util.UUID
import org.json.JSONArray
import org.json.JSONObject

class DaemonException(message: String, val status: Int? = null) : Exception(message)

/** Wording for a failed request. */
data class DaemonMessages(
    val rejectedToken: String = "The server rejected this token.",
    val httpStatus: (Int) -> String = { "The server returned HTTP $it." },
)

class DaemonClient(private val config: DaemonConfig, private val messages: DaemonMessages = DaemonMessages()) {

    fun health(): JSONObject = JSONObject(send("GET", "/health", null))

    fun listSessions(): List<SessionSummary> = SessionSummary.listFromJson(JSONArray(send("GET", "/sessions", null)))

    fun createSession(workspaceRoot: String, title: String): String {
        val body = JSONObject().put("workspaceRoot", workspaceRoot).put("title", title)
        return JSONObject(send("POST", "/sessions", body.toString())).getString("id")
    }

    fun eventHistory(sessionId: String): JSONArray {
        val raw = send("GET", "/sessions/${encode(sessionId)}/events/history", null)
        return if (raw.trimStart().startsWith("[")) JSONArray(raw) else JSONObject(raw).getJSONArray("events")
    }

    fun sendMessage(sessionId: String, text: String, nonce: String, workspaceRoot: String?) {
        val body = JSONObject().put("text", text).put("nonce", nonce)
        workspaceRoot?.trim()?.takeIf { it.isNotEmpty() }?.let { body.put("workspaceRoot", it) }
        send("POST", "/sessions/${encode(sessionId)}/messages", body.toString())
    }

    /** Steers the running turn, or sends a new message when none is running. */
    fun submit(sessionId: String, text: String, turnRunning: Boolean) {
        if (turnRunning) steer(sessionId, text) else sendMessage(sessionId, text, UUID.randomUUID().toString(), null)
    }

    fun resolveToolApproval(sessionId: String, toolCallId: String, approved: Boolean) {
        val body = JSONObject().put("toolCallId", toolCallId).put("approved", approved)
        send("POST", "/sessions/${encode(sessionId)}/tool-approval", body.toString())
    }

    fun answerQuestion(sessionId: String, questionId: String, answers: List<String>) {
        val map = JSONObject()
        answers.forEachIndexed { index, answer -> map.put(index.toString(), answer) }
        val body = JSONObject().put("questionId", questionId).put("answers", map)
        send("POST", "/sessions/${encode(sessionId)}/answer-question", body.toString())
    }

    fun resolvePlan(sessionId: String, planId: String, approved: Boolean) {
        val body = JSONObject().put("planId", planId).put("approved", approved)
        send("POST", "/sessions/${encode(sessionId)}/resolve-plan", body.toString())
    }

    fun interrupt(sessionId: String) {
        send("POST", "/sessions/${encode(sessionId)}/interrupt", null)
    }

    fun steer(sessionId: String, text: String) {
        send("POST", "/sessions/${encode(sessionId)}/steer", JSONObject().put("text", text).toString())
    }

    fun setModel(sessionId: String, model: String) {
        send("PATCH", "/sessions/${encode(sessionId)}", JSONObject().put("model", model).toString())
    }

    fun deleteSession(sessionId: String) {
        send("DELETE", "/sessions/${encode(sessionId)}", null)
    }

    fun streamEvents(sessionId: String, after: Long, shouldStop: () -> Boolean, onEvent: (JSONObject) -> Unit) {
        val connection = open("GET", "/sessions/${encode(sessionId)}/events?after=$after")
        connection.setRequestProperty("Accept", "text/event-stream")
        try {
            ensureOk(connection)
            BufferedReader(InputStreamReader(connection.inputStream, Charsets.UTF_8)).use { reader ->
                val data = StringBuilder()
                while (!shouldStop()) {
                    val line = reader.readLine() ?: break
                    when {
                        line.startsWith("data:") -> data.append(line.removePrefix("data:").trimStart())
                        line.isEmpty() && data.isNotEmpty() -> {
                            onEvent(JSONObject(data.toString()))
                            data.clear()
                        }
                    }
                }
            }
        } finally {
            connection.disconnect()
        }
    }

    private fun send(method: String, path: String, jsonBody: String?): String {
        val connection = open(method, path)
        try {
            if (jsonBody != null) {
                connection.doOutput = true
                connection.setRequestProperty("Content-Type", "application/json")
                connection.outputStream.use { it.write(jsonBody.toByteArray(Charsets.UTF_8)) }
            }
            ensureOk(connection)
            return connection.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
        } finally {
            connection.disconnect()
        }
    }

    private fun open(method: String, path: String): HttpURLConnection {
        val url = URL(config.base + path)
        return (url.openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = 15_000
            readTimeout = 60_000
            setRequestProperty("Authorization", "Bearer ${config.token}")
        }
    }

    private fun ensureOk(connection: HttpURLConnection) {
        val status = connection.responseCode
        if (status !in 200..299) {
            val detail = connection.errorStream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() }.orEmpty()
            throw DaemonException(
                if (status == 401 || status == 403) messages.rejectedToken
                else messages.httpStatus(status) + detail.take(200).let { if (it.isEmpty()) "" else " $it" },
                status,
            )
        }
    }

    private fun encode(value: String): String = URLEncoder.encode(value, "UTF-8").replace("+", "%20")
}
