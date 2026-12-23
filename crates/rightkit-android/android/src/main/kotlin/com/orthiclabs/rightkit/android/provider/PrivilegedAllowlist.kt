package com.orthiclabs.rightkit.android.provider

import android.content.Context
import java.io.IOException
import java.io.InputStream

/** The privileged-browser allowlist the app ships as an asset. It fails closed: unreadable trusts no browser. */
public object PrivilegedAllowlist {
    public const val EMPTY: String = "{\"apps\":[]}"

    public fun load(context: Context, asset: String): String = read { context.assets.open(asset) }

    public fun read(open: () -> InputStream): String =
        try {
            open().bufferedReader(Charsets.UTF_8).use { it.readText() }
        } catch (e: IOException) {
            EMPTY
        }
}
