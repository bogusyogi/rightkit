package com.orthiclabs.rightkit.android.provider

/**
 * The app's native vault calls, as the provider and autofill flows need them. Each answers the `rightkit-vault-provider`
 * envelope. An implementation must not keep a root key.
 */
public interface VaultEngine {
    public fun relyingParty(purpose: Int, requestJson: String): NativeCall

    public fun decideAppBinding(assetLinksJson: String, packageName: String, certSha256Hex: String): NativeCall

    public fun listPasskeys(rootKey: ByteArray, callerJson: String, requestJson: String): NativeCall

    public fun createPasskey(rootKey: ByteArray, callerJson: String, requestJson: String, userProof: Int): NativeCall

    public fun getAssertion(
        rootKey: ByteArray,
        callerJson: String,
        requestJson: String,
        credentialId: String,
        userProof: Int,
    ): NativeCall

    public fun listLogins(rootKey: ByteArray, targetJson: String): NativeCall

    public fun revealLogin(rootKey: ByteArray, itemId: String, targetJson: String): NativeCall

    public fun saveLogin(
        rootKey: ByteArray,
        targetJson: String,
        title: String,
        username: String,
        password: String,
    ): NativeCall
}
