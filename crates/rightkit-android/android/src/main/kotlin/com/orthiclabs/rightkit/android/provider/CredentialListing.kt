package com.orthiclabs.rightkit.android.provider

/** A passkey that may answer a request, with the names to show. */
public class PasskeyRow(
    public val credentialId: String,
    public val userName: String,
    public val displayName: String,
)

/** A saved password that may answer a request, with the name to show. */
public class LoginRow(
    public val id: String,
    public val userName: String,
)

/**
 * What a provider lists for a get request. The native calls come in as lambdas and Rust checks the caller on every list; a
 * refused or unreadable answer lists nothing. Blocking (network and vault file): call off the main thread.
 */
public object CredentialListing {
    /** The assetlinks file is fetched only for a caller that is not a privileged browser. Nothing is signed here. */
    public fun passkeys(
        caller: CallingApp,
        requestJson: String,
        relyingParty: (requestJson: String) -> NativeCall,
        list: (callerJson: String) -> NativeCall,
        fetchLinks: (rpId: String) -> String? = { AssetLinks.fetch(it) },
    ): List<PasskeyRow> {
        val rpId = relyingParty(requestJson).okText("rp_id")
        val links = if (caller.privilegedOrigin == null && rpId != null) fetchLinks(rpId) else null
        // A listing carries no client data hash.
        val listed = list(caller.callerJson(null, links))
        if (!listed.ok) return emptyList()
        val candidates = listed.json.optJSONArray("candidates") ?: return emptyList()
        val rows = mutableListOf<PasskeyRow>()
        for (i in 0 until candidates.length()) {
            val candidate = candidates.optJSONObject(i) ?: continue
            val id = candidate.optString("credential_id", "")
            if (id.isEmpty()) continue
            val rp = candidate.optString("rp_id", "")
            val user = candidate.optString("user_name", "").ifBlank { rp }
            val display = candidate.optString("user_display_name", "").ifBlank { user }
            rows += PasskeyRow(id, user, display)
        }
        return rows
    }

    /** [fallbackName] is shown for a login that has neither a username nor a title. */
    public fun logins(
        caller: CallingApp,
        fallbackName: String,
        list: (targetJson: String) -> NativeCall,
    ): List<LoginRow> {
        val listed = list(caller.targetJson())
        if (!listed.ok) return emptyList()
        val logins = listed.json.optJSONArray("logins") ?: return emptyList()
        val rows = mutableListOf<LoginRow>()
        for (i in 0 until logins.length()) {
            val login = logins.optJSONObject(i) ?: continue
            val id = login.optString("id", "")
            if (id.isEmpty()) continue
            val user = login.optString("username", "").ifBlank { login.optString("title", fallbackName) }
            rows += LoginRow(id, user)
        }
        return rows
    }
}
