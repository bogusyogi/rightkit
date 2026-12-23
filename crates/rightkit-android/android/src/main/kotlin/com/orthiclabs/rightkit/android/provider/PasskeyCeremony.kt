package com.orthiclabs.rightkit.android.provider

import com.orthiclabs.rightkit.android.unlock.OperationThreads

/**
 * The order of a passkey creation or signature: prepare the caller, verify the person, one native call with proof, then
 * deliver or unknown.
 */
public object PasskeyCeremony {
    /** `purpose` of [VaultEngine.relyingParty]. */
    public const val PURPOSE_GET: Int = 0
    public const val PURPOSE_CREATE: Int = 1

    /** The only `userProof` that signs or creates. Rust: `rightkit_android::proof::USER_PROOF_VERIFICATION`. */
    public const val PROOF_VERIFICATION: Int = 1

    /**
     * [prepare] runs on the worker and returns the caller JSON, or null to refuse before any prompt. [verify] prompts the
     * person and runs `call` with the released key; it owns the cancel and failure paths. [sign] is reached only through it.
     */
    public fun run(
        threads: OperationThreads,
        prepare: () -> String?,
        verify: (call: (rootKey: ByteArray) -> NativeCall, onAnswer: (NativeCall) -> Unit) -> Unit,
        sign: (rootKey: ByteArray, callerJson: String, userProof: Int) -> NativeCall,
        deliver: (responseJson: String) -> Unit,
        unknown: () -> Unit,
    ) {
        threads.background {
            val callerJson = prepare()
            threads.foreground {
                if (callerJson == null) {
                    unknown()
                } else {
                    verify(
                        { key -> sign(key, callerJson, PROOF_VERIFICATION) },
                        { answer ->
                            val responseJson = answer.okText("response_json")
                            if (responseJson == null) unknown() else deliver(responseJson)
                        },
                    )
                }
            }
        }
    }
}
