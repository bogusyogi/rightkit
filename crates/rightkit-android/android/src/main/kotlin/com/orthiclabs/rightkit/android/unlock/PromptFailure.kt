package com.orthiclabs.rightkit.android.unlock

/** What an unlock failure means to whoever asked for the operation. */
public object PromptFailure {
    /** The person cancelled. Every other failure is "unknown" to the caller, never a cancel. */
    public fun isCancel(failure: UnlockFailure): Boolean = failure == UnlockFailure.CANCELLED

    /** The person must be told the device is not set up (never enrolled, or the key was invalidated). */
    public fun needsSetUp(failure: UnlockFailure): Boolean =
        failure == UnlockFailure.NOT_ENROLLED || failure == UnlockFailure.INVALIDATED
}
