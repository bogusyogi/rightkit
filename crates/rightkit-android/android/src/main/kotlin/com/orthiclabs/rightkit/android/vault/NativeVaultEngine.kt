package com.orthiclabs.rightkit.android.vault

import com.orthiclabs.rightkit.android.provider.NativeCall
import com.orthiclabs.rightkit.android.provider.VaultEngine
import org.json.JSONObject

/** The native vault calls of [NativeVault], as the provider and autofill flows take them. */
public object NativeVaultEngine : VaultEngine {
    /**
     * Whether the loaded library is the one this code was written against. The system starts the services without the
     * launcher, so every call asks. Read once: the app's Application loads the library before any of them.
     */
    public val abiMatches: Boolean by lazy {
        NativeCall.abiMatches(NativeVault.ABI_VERSION) { NativeVault.nativeAbiVersion() }
    }

    /** The answer of [call], or a refusal without calling when the library is missing or another version. */
    private fun answer(call: () -> String?): NativeCall = NativeCall.guarded { if (abiMatches) call() else null }

    override fun relyingParty(purpose: Int, requestJson: String): NativeCall =
        answer { NativeVault.nativeRelyingParty(purpose, requestJson) }

    override fun decideAppBinding(assetLinksJson: String, packageName: String, certSha256Hex: String): NativeCall =
        answer { NativeVault.nativeDecideAppBinding(assetLinksJson, packageName, certSha256Hex) }

    override fun listPasskeys(rootKey: ByteArray, callerJson: String, requestJson: String): NativeCall =
        answer { NativeVault.nativeListPasskeys(rootKey, callerJson, requestJson) }

    override fun createPasskey(rootKey: ByteArray, callerJson: String, requestJson: String, userProof: Int): NativeCall =
        answer { NativeVault.nativeCreatePasskey(rootKey, callerJson, requestJson, userProof) }

    override fun getAssertion(
        rootKey: ByteArray,
        callerJson: String,
        requestJson: String,
        credentialId: String,
        userProof: Int,
    ): NativeCall =
        answer {
            NativeVault.nativeGetAssertion(rootKey, callerJson, requestJson, credentialId, userProof)
        }

    override fun listLogins(rootKey: ByteArray, targetJson: String): NativeCall =
        answer { NativeVault.nativeListLogins(rootKey, targetJson) }

    override fun revealLogin(rootKey: ByteArray, itemId: String, targetJson: String): NativeCall =
        answer { NativeVault.nativeRevealLogin(rootKey, itemId, targetJson) }

    override fun saveLogin(
        rootKey: ByteArray,
        targetJson: String,
        title: String,
        username: String,
        password: String,
    ): NativeCall =
        answer { NativeVault.nativeSaveLogin(rootKey, targetJson, title, username, password) }

    public fun accountSignIn(requestJson: String, accountPassword: String, masterPassword: String): NativeCall =
        answer { NativeVault.nativeAccountSignIn(requestJson, accountPassword, masterPassword) }

    // Pairing: each is one `op` of `nativeAccountSignIn`. The native side holds the pairing in progress.

    /** Joins with another device's invitation: `screen` is `waiting_offer`. */
    public fun joinBegin(email: String, accountPassword: String, totp: String, invitation: String): NativeCall =
        pairing(
            JSONObject().put("op", "join_begin").put("email", email).put("totp", totp).put("invitation", invitation),
            accountPassword,
        )

    /**
     * As far as the pairing goes now: `screen` is `waiting_offer`, `confirm_code` (with `code`), `waiting_bundle` or
     * `done` (with what [accountSignIn] answers). `code` is what the other device shows, or null.
     */
    public fun joinStep(code: String?): NativeCall =
        pairing(JSONObject().put("op", "join_step").put("code", code ?: JSONObject.NULL))

    public fun joinClose(): NativeCall = pairing(JSONObject().put("op", "join_close"))

    private fun pairing(request: JSONObject, accountPassword: String = ""): NativeCall =
        answer { NativeVault.nativeAccountSignIn(request.toString(), accountPassword, "") }

    // Recovery: each is one `op` of `nativeAccountRecover`. `pending` and `proof` are opaque and secret.

    /** Starts the Cloudflare sign-in: `url` to open, and `pending` for [cloudflareFinish]. */
    public fun cloudflareBegin(clientId: String, redirectUri: String): NativeCall =
        recovery(JSONObject().put("op", "cf_begin").put("client_id", clientId).put("redirect_uri", redirectUri))

    /** The address the browser came back to: `proof`, for one of the two recoveries below. */
    public fun cloudflareFinish(callbackUrl: String, pending: String): NativeCall =
        recovery(JSONObject().put("op", "cf_finish").put("callback_url", callbackUrl).put("pending", pending))

    /** A forgotten master password. */
    public fun accountRecover(proof: String, recoveryCode: String, newPassword: String): NativeCall =
        recovery(
            JSONObject().put("op", "recover").put("proof", proof),
            recoveryCode = recoveryCode,
            newPassword = newPassword,
        )

    /** A forgotten Ward login: replaces it with this address and account password. */
    public fun recoverBindEmail(proof: String, email: String, accountPassword: String): NativeCall =
        recovery(
            JSONObject().put("op", "recover_bind_email").put("proof", proof).put("email", email),
            accountPassword = accountPassword,
        )

    private fun recovery(
        request: JSONObject,
        accountPassword: String = "",
        recoveryCode: String = "",
        newPassword: String = "",
    ): NativeCall =
        answer { NativeVault.nativeAccountRecover(request.toString(), accountPassword, recoveryCode, newPassword) }

    public fun syncPass(rootKey: ByteArray, deviceSeeds: ByteArray, requestJson: String): NativeCall =
        answer { NativeVault.nativeSyncPass(rootKey, deviceSeeds, requestJson) }

    public fun accountWipe(): NativeCall =
        answer { NativeVault.nativeAccountWipe() }
}
