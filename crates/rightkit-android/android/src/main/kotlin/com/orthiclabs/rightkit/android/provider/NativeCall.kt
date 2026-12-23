package com.orthiclabs.rightkit.android.provider

import org.json.JSONException
import org.json.JSONObject

/**
 * One answer of the native vault, in the envelope `rightkit-vault-provider` `ops::envelope` writes: `{"ok":true,...}` or
 * `{"ok":false,"error":...,"detail":...}`. It never logs a value.
 */
public class NativeCall private constructor(
    public val ok: Boolean,
    public val error: String,
    public val detail: String,
    public val json: JSONObject,
) {
    /** A string field, or null when it is missing or JSON null (`optString` would turn JSON null into "null"). */
    public fun text(name: String): String? = if (json.isNull(name)) null else json.optString(name)

    /** [text], but only of an answer that succeeded. */
    public fun okText(name: String): String? = if (ok) text(name) else null

    public companion object {
        /**
         * The result of an `external fun`, or null when the native library or symbol is missing. A missing library is a
         * refusal, not a crash.
         */
        public fun <T> linked(call: () -> T?): T? =
            try {
                call()
            } catch (e: UnsatisfiedLinkError) {
                null
            }

        /** [of] over an `external fun` that returns the envelope; a link error reads as a refusal. */
        public fun guarded(call: () -> String?): NativeCall = of(linked(call))

        /** True only when the library is present and answers exactly the ABI version [expected]. */
        public fun abiMatches(expected: Int, version: () -> Int): Boolean = linked<Int>(version) == expected

        /** A null or unreadable answer is a refusal, never a success. */
        public fun of(text: String?): NativeCall {
            if (text == null) return NativeCall(false, "native_failure", "", JSONObject())
            return try {
                val json = JSONObject(text)
                NativeCall(
                    ok = json.optBoolean("ok", false),
                    error = json.optString("error", ""),
                    detail = json.optString("detail", ""),
                    json = json,
                )
            } catch (e: JSONException) {
                NativeCall(false, "native_failure", "unreadable answer", JSONObject())
            }
        }
    }
}
