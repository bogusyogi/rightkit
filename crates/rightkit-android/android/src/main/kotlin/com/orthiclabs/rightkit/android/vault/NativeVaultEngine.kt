package com.orthiclabs.rightkit.android.vault

import com.orthiclabs.rightkit.android.provider.NativeCall
import com.orthiclabs.rightkit.android.provider.VaultEngine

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

    public fun accountRecover(
        requestJson: String,
        accountPassword: String,
        recoveryCode: String,
        newPassword: String,
    ): NativeCall =
        answer { NativeVault.nativeAccountRecover(requestJson, accountPassword, recoveryCode, newPassword) }

    public fun syncPass(rootKey: ByteArray, deviceSeeds: ByteArray, requestJson: String): NativeCall =
        answer { NativeVault.nativeSyncPass(rootKey, deviceSeeds, requestJson) }

    public fun accountWipe(): NativeCall =
        answer { NativeVault.nativeAccountWipe() }
}
