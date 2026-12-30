package com.orthiclabs.rightkit.android.launcher

import org.json.JSONObject

/** The screen to draw. [BROKEN]: the native library does not match this build; the rest are the native screen state's. */
public enum class LauncherMode { BROKEN, CREATE, RECOVERY_CODE, ENROL, REENROL, LOCKED, UNLOCKED }

/** One row of the list, with no secret. [kind] is `login`, `card` or `address`. */
public class LauncherRow(
    public val kind: String,
    public val title: String,
    public val username: String,
    public val cardholder: String,
    public val lastFour: String,
    public val lines: List<String>,
)

/**
 * What the native screen state answers. It decides everything; this only carries it to the screen. [notice] is a code the app
 * words; [recoveryCode] is set only on [LauncherMode.RECOVERY_CODE]; [effect] asks the driver to act.
 */
public class LauncherView(
    public val mode: LauncherMode,
    public val notice: String? = null,
    public val epoch: Long = 0,
    public val rows: List<LauncherRow> = emptyList(),
    public val total: Int = 0,
    public val query: String = "",
    public val recoveryCode: String? = null,
    public val email: String = "",
    public val existingAccount: Boolean = false,
    public val totpNeeded: Boolean = false,
    internal val effect: String? = null,
) {
    internal companion object {
        /** Null when the answer is a refusal or a shape this build does not know. */
        fun parse(json: JSONObject): LauncherView? {
            if (!json.optBoolean("ok", false)) return null
            val mode = LauncherMode.values().firstOrNull { it.name.lowercase() == json.optString("mode") } ?: return null
            val rows = json.optJSONArray("rows")
            return LauncherView(
                mode = mode,
                notice = json.text("notice"),
                epoch = json.optLong("epoch"),
                rows = (0 until (rows?.length() ?: 0)).mapNotNull { rows?.optJSONObject(it) }.map { row(it) },
                total = json.optInt("total"),
                query = json.optString("query"),
                recoveryCode = json.text("recovery_code"),
                email = json.optString("email"),
                existingAccount = json.optBoolean("existing_account"),
                totpNeeded = json.optBoolean("totp_needed"),
                effect = json.text("effect"),
            )
        }

        private fun JSONObject.text(name: String): String? = if (isNull(name)) null else optString(name)

        private fun row(json: JSONObject): LauncherRow {
            val lines = json.optJSONArray("lines")
            return LauncherRow(
                kind = json.optString("kind"),
                title = json.optString("title"),
                username = json.optString("username"),
                cardholder = json.optString("cardholder"),
                lastFour = json.optString("last_four"),
                lines = (0 until (lines?.length() ?: 0)).map { lines?.optString(it).orEmpty() },
            )
        }
    }
}
