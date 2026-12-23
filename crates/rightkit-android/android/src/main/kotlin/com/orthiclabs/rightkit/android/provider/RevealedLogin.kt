package com.orthiclabs.rightkit.android.provider

/** The one secret read: both values of a successful reveal answer, or nothing. */
public class RevealedLogin private constructor(
    public val username: String,
    public val password: String,
) {
    public companion object {
        public fun of(answer: NativeCall): RevealedLogin? {
            val username = answer.okText("username") ?: return null
            val password = answer.okText("password") ?: return null
            return RevealedLogin(username, password)
        }
    }
}
