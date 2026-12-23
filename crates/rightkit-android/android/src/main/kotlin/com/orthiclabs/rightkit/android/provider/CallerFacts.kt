package com.orthiclabs.rightkit.android.provider

import android.content.pm.PackageManager
import android.content.pm.SigningInfo
import java.security.MessageDigest
import java.util.Base64
import org.json.JSONArray
import org.json.JSONObject

/**
 * What the OS verified about a Credential Manager caller. It decides nothing: `rightkit-vault-provider` holds the rules and
 * reads the JSON built here (`caller.rs` and `logins.rs`).
 *
 * [packageName] and [signerDigests] come from the system, never from a value the calling app reports about itself.
 * [privilegedOrigin] is the origin the framework resolved against the privileged-browser allowlist, or null for every other
 * caller.
 */
public class CallingApp(
    public val packageName: String,
    public val signerDigests: List<String>,
    public val privilegedOrigin: String?,
) {
    /**
     * The caller JSON of a passkey listing, creation or signature.
     *
     * @param clientDataHash the hash a privileged browser supplied, or null (always null for a listing).
     * @param assetLinks the text of the relying party's assetlinks file, only for a caller that is not privileged.
     */
    public fun callerJson(clientDataHash: ByteArray?, assetLinks: String?): String {
        val json = JSONObject()
        json.put("package", packageName)
        json.put("signer_cert_sha256", JSONArray(signerDigests))
        json.put("privileged_origin", privilegedOrigin ?: JSONObject.NULL)
        json.put(
            "client_data_hash",
            if (clientDataHash == null) JSONObject.NULL else CallerFacts.b64url(clientDataHash),
        )
        json.put("asset_links", assetLinks ?: JSONObject.NULL)
        return json.toString()
    }

    /** The target JSON of the login functions. The web origin is present only for a privileged browser. */
    public fun targetJson(): String {
        val json = JSONObject()
        json.put("package", packageName)
        json.put("signer_cert_sha256", JSONArray(signerDigests))
        json.put("web_origin", privilegedOrigin ?: JSONObject.NULL)
        json.put("origin_framework_verified", privilegedOrigin != null)
        return json.toString()
    }
}

/** How the facts about a caller are collected from the platform. */
public object CallerFacts {
    /**
     * SHA-256 of each current APK signing certificate, lower-case hex, as a Digital Asset Links file lists them (colons
     * aside). `signingCertificateHistory` is deliberately never read: a key that was rotated away must not be accepted.
     */
    public fun signerDigests(signingInfo: SigningInfo?): List<String> {
        val signers = signingInfo?.apkContentsSigners ?: return emptyList()
        return digestsOf(signers.map { it.toByteArray() })
    }

    internal fun digestsOf(certificates: List<ByteArray>): List<String> =
        certificates.map { certificate ->
            MessageDigest.getInstance("SHA-256").digest(certificate).joinToString("") { "%02x".format(it) }
        }

    /**
     * The privileged origin [read] returns (`CallingAppInfo.getOrigin(allowlist)`). An empty origin and any failure (an
     * empty or malformed allowlist) are read as "not privileged".
     */
    public fun privilegedOrigin(read: () -> String?): String? =
        try {
            read()?.takeIf { it.isNotEmpty() }
        } catch (e: RuntimeException) {
            null
        }

    /**
     * The target JSON of an Autofill request: the foreground app as the system names it, with the page it reports. The page
     * is never marked as verified: Rust believes it only if this app is on [allowlist].
     */
    public fun autofillTargetJson(
        packageName: String,
        signerDigests: List<String>,
        webOrigin: String?,
        allowlist: String,
    ): String {
        val json = JSONObject()
        json.put("package", packageName)
        json.put("signer_cert_sha256", JSONArray(signerDigests))
        json.put("web_origin", webOrigin ?: JSONObject.NULL)
        json.put("origin_framework_verified", false)
        json.put("allowlist", allowlist)
        return json.toString()
    }

    /** As above, with the signers from the system's record of the package. Null when the system does not know it. */
    public fun autofillTargetJson(
        packageManager: PackageManager,
        packageName: String,
        webOrigin: String?,
        allowlist: String,
    ): String? {
        val info = try {
            packageManager.getPackageInfo(packageName, PackageManager.GET_SIGNING_CERTIFICATES)
        } catch (e: PackageManager.NameNotFoundException) {
            return null
        }
        return autofillTargetJson(packageName, signerDigests(info.signingInfo), webOrigin, allowlist)
    }

    internal fun b64url(bytes: ByteArray): String = Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)
}
