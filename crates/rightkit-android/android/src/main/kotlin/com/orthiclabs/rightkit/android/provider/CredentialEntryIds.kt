package com.orthiclabs.rightkit.android.provider

/** What one provider entry carries to the activity that answers it: the kind and the id, never a secret. */
public object CredentialEntryIds {
    public const val EXTRA_KIND: String = "com.orthiclabs.rightkit.extra.KIND"
    public const val EXTRA_ID: String = "com.orthiclabs.rightkit.extra.ID"
    public const val KIND_PASSKEY: String = "passkey"
    public const val KIND_PASSWORD: String = "password"

    /** Distinct per entry, so one entry's extras never replace another's. */
    public fun requestCode(kind: String, id: String): Int = "$kind:$id".hashCode()
}
