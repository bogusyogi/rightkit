package com.orthiclabs.rightkit.android.agent

import android.content.Context

/**
 * The paired daemon. Address, label and kind are kept in the host's [preferencesName]; the token
 * goes only through the host's vault functions and is never written here.
 */
class PairingStore(
    context: Context,
    preferencesName: String,
    private val saveToken: (String) -> Boolean,
    private val loadToken: () -> String?,
    private val clearToken: () -> Unit,
) {
    private val prefs = context.applicationContext.getSharedPreferences(preferencesName, Context.MODE_PRIVATE)

    /** Checks that the daemon answers, then saves. Blocks; false when the pairing was not saved. */
    fun pair(client: DaemonClient, config: DaemonConfig): Boolean {
        client.health()
        return save(config)
    }

    fun save(config: DaemonConfig): Boolean {
        if (!saveToken(config.token)) return false
        return prefs.edit()
            .putString(KEY_BASE, config.base)
            .putString(KEY_LABEL, config.label)
            .putString(KEY_TARGET, config.targetKind.name)
            .commit()
    }

    fun load(): DaemonConfig? {
        val base = prefs.getString(KEY_BASE, null) ?: return null
        val token = loadToken() ?: return null
        val target = runCatching {
            DaemonConfig.TargetKind.valueOf(prefs.getString(KEY_TARGET, "").orEmpty())
        }.getOrDefault(DaemonConfig.TargetKind.COMPUTER)
        return DaemonConfig.of(base, token, prefs.getString(KEY_LABEL, "").orEmpty(), target)
    }

    fun clear() {
        prefs.edit().clear().apply()
        clearToken()
    }

    private companion object {
        const val KEY_BASE = "base"
        const val KEY_LABEL = "label"
        const val KEY_TARGET = "target"
    }
}
