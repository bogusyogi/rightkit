package com.orthiclabs.rightkit.android.vault

/**
 * The JNI surface of the Rust macro `rightkit_android::export_vault_jni!` (`src/vault_exports.rs`): plain data in and out, no
 * handle and no state. The symbols are `Java_com_orthiclabs_rightkit_android_vault_NativeVault_<method>`; rename neither side
 * alone. `RightKit.init` loads the library that holds them.
 *
 * The JSON functions return a JSON string, or null when the native side itself failed (a JNI error or a panic), and none
 * throws. Use [com.orthiclabs.rightkit.android.provider.NativeCall] to read the answer. `nativeEnrol` returns the root key
 * bytes, or null for any refusal; `nativeAbiVersion` returns an Int. The root key is a `ByteArray` the caller wipes after the
 * call.
 */
internal object NativeVault {
    /** The ABI this Kotlin side was written against; [nativeAbiVersion] must answer exactly this. */
    const val ABI_VERSION: Int = 2

    @JvmStatic external fun nativeAbiVersion(): Int

    /** The root key for the Keystore to seal (the caller wipes it), or null. Password and Secret Key are Java Strings. */
    @JvmStatic external fun nativeEnrol(password: String, secretKey: String): ByteArray?

    /** The cards and addresses a list may show, with no secret: `{"ok":true,"cards":[...],"addresses":[...]}`. */
    @JvmStatic external fun nativeFillItems(rootKey: ByteArray): String?

    @JvmStatic external fun nativeRelyingParty(purpose: Int, requestJson: String): String?

    @JvmStatic external fun nativeDecideAppBinding(
        assetLinksJson: String,
        packageName: String,
        certSha256Hex: String,
    ): String?

    @JvmStatic external fun nativeListPasskeys(
        rootKey: ByteArray,
        callerJson: String,
        requestJson: String,
    ): String?

    @JvmStatic external fun nativeCreatePasskey(
        rootKey: ByteArray,
        callerJson: String,
        requestJson: String,
        userProof: Int,
    ): String?

    @JvmStatic external fun nativeGetAssertion(
        rootKey: ByteArray,
        callerJson: String,
        requestJson: String,
        credentialId: String,
        userProof: Int,
    ): String?

    @JvmStatic external fun nativeListLogins(rootKey: ByteArray, targetJson: String): String?

    @JvmStatic external fun nativeRevealLogin(rootKey: ByteArray, itemId: String, targetJson: String): String?

    @JvmStatic external fun nativeSaveLogin(
        rootKey: ByteArray,
        targetJson: String,
        title: String,
        username: String,
        password: String,
    ): String?
}
