package com.orthiclabs.rightkit.android.agent

/**
 * Loads the host's native library. Null when it loaded; otherwise the loader's own reason, or the
 * host's [missing] or [blocked] wording when it gave none.
 */
fun loadNativeLibrary(name: String, missing: String, blocked: String): String? = try {
    System.loadLibrary(name)
    null
} catch (error: UnsatisfiedLinkError) {
    error.message ?: missing
} catch (error: SecurityException) {
    error.message ?: blocked
}
