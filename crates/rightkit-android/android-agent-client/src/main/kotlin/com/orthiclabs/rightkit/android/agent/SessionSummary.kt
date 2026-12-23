package com.orthiclabs.rightkit.android.agent

import org.json.JSONArray
import org.json.JSONObject

/** One session row, as the daemon lists it and as [OfflineCache] stores it. */
data class SessionSummary(
    val id: String,
    val title: String,
    val model: String,
    val workspaceRoot: String?,
    val updatedAt: String?,
) {
    /** The model, workspace and update time the daemon gave, leaving out the ones it did not. */
    val details: List<String> get() = listOfNotNull(model.ifEmpty { null }, workspaceRoot, updatedAt)

    fun toJson(): JSONObject = JSONObject()
        .put("id", id)
        .put("title", title)
        .put("model", model)
        .put("workspaceRoot", workspaceRoot ?: "")
        .put("updatedAt", updatedAt ?: "")

    companion object {
        fun fromJson(row: JSONObject): SessionSummary = SessionSummary(
            id = row.getString("id"),
            title = row.optString("title", row.getString("id")),
            model = row.optString("model", ""),
            workspaceRoot = row.optString("workspaceRoot").ifEmpty { null },
            updatedAt = row.optString("updatedAt").ifEmpty { null },
        )

        fun listFromJson(rows: JSONArray): List<SessionSummary> =
            (0 until rows.length()).map { fromJson(rows.getJSONObject(it)) }
    }
}
