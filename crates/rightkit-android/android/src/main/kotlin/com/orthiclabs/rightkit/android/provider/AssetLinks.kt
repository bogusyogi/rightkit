package com.orthiclabs.rightkit.android.provider

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import javax.net.ssl.HttpsURLConnection

/**
 * The relying party's Digital Asset Links file.
 *
 * The file is the relying party's own statement of which Android apps (package and signing certificate) may use its passkeys and
 * saved logins. This fetches it directly from the relying party's host, over https, with no redirect, a short timeout and a size
 * cap. Blocking: call from a worker thread. The text is only ever read by the caller's parser, which skips anything that is not
 * exactly the documented shape.
 *
 * There is no cache. Every binding decision downloads the file again, so a certificate or package a relying party has removed is
 * refused on the next request, not after a time-to-live. The price is one fetch per request.
 */
public object AssetLinks {
    private const val MAX_BYTES = 256 * 1024
    private const val TIMEOUT_MS = 5_000
    private const val MAX_HOST_LENGTH = 253

    // Lower-case ASCII labels only. A relying party id that is not already in that form (a Unicode name) is not fetched at all,
    // so no look-alike host can be built from it; the passkey core refuses it as well.
    private val HOST = Regex("^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?(\\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)+$")

    /** Whether [rpId] is a host this file may be fetched from. A refusal here makes no network call. */
    public fun isFetchable(rpId: String): Boolean = rpId.length <= MAX_HOST_LENGTH && HOST.matches(rpId)

    /** The assetlinks text for [rpId], or null when it cannot be fetched as a plain 200 response. Null binds nothing. */
    public fun fetch(rpId: String): String? {
        if (!isFetchable(rpId)) return null
        return download(rpId)
    }

    private fun download(rpId: String): String? {
        var connection: HttpsURLConnection? = null
        return try {
            val url = URL("https://$rpId/.well-known/assetlinks.json")
            val opened = url.openConnection() as? HttpsURLConnection ?: return null
            connection = opened
            opened.instanceFollowRedirects = false
            opened.connectTimeout = TIMEOUT_MS
            opened.readTimeout = TIMEOUT_MS
            opened.requestMethod = "GET"
            opened.useCaches = false
            opened.setRequestProperty("Accept", "application/json")
            if (opened.responseCode != HttpURLConnection.HTTP_OK) return null
            opened.inputStream.use { stream ->
                val buffer = ByteArrayOutputStream()
                val chunk = ByteArray(8 * 1024)
                while (true) {
                    val read = stream.read(chunk)
                    if (read < 0) break
                    if (buffer.size() + read > MAX_BYTES) return null
                    buffer.write(chunk, 0, read)
                }
                buffer.toString(Charsets.UTF_8.name())
            }
        } catch (e: IOException) {
            null
        } finally {
            connection?.disconnect()
        }
    }
}
