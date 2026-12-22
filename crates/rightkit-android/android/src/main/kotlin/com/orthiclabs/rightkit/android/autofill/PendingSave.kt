package com.orthiclabs.rightkit.android.autofill

import android.os.SystemClock

/**
 * The one login an autofill save request is waiting to save, between the save request (a service: no screen, no prompt) and
 * the confirmation screen, where the person confirms and is verified.
 *
 * It lives in this process's memory only, for [ttlMs] after [put], and is handed out once: never in an intent extra, a file or a
 * log. [now] is the clock, in milliseconds. The password is a Java `String` because the autofill framework hands it over as
 * text; it cannot be wiped, only dropped.
 */
public class PendingSaveSlot(
    private val now: () -> Long,
    private val ttlMs: Long = DEFAULT_TTL_MS,
) {
    public class Entry(
        public val targetJson: String,
        public val title: String,
        public val username: String,
        public val password: String,
        public val expiresAt: Long,
    )

    @Volatile
    private var entry: Entry? = null

    public fun put(targetJson: String, title: String, username: String, password: String) {
        entry = Entry(targetJson, title, username, password, now() + ttlMs)
    }

    /** The waiting login, once, if it has not expired. A login that has expired is dropped and not returned. */
    @Synchronized
    public fun take(): Entry? {
        val taken = entry
        entry = null
        return taken?.takeIf { now() < it.expiresAt }
    }

    public companion object {
        /** Two minutes: the time a person has to confirm a save. */
        public const val DEFAULT_TTL_MS: Long = 2 * 60 * 1000L
    }
}

/** The process's one slot, on the device's elapsed-realtime clock. */
public object PendingSave {
    private val slot = PendingSaveSlot(now = { SystemClock.elapsedRealtime() })

    public fun put(targetJson: String, title: String, username: String, password: String): Unit =
        slot.put(targetJson, title, username, password)

    /** The waiting login, once, if it has not expired. */
    public fun take(): PendingSaveSlot.Entry? = slot.take()
}
