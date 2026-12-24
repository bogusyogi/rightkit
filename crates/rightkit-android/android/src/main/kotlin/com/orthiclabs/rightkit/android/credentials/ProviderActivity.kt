package com.orthiclabs.rightkit.android.credentials

import android.app.Activity
import android.content.Intent
import androidx.annotation.RequiresApi
import androidx.credentials.exceptions.CreateCredentialCancellationException
import androidx.credentials.exceptions.CreateCredentialUnknownException
import androidx.credentials.exceptions.GetCredentialCancellationException
import androidx.credentials.exceptions.GetCredentialUnknownException
import androidx.credentials.provider.PendingIntentHandler
import com.orthiclabs.rightkit.android.provider.VaultEngine
import com.orthiclabs.rightkit.android.provider.PrivilegedAllowlist
import com.orthiclabs.rightkit.android.provider.vaultBinding
import com.orthiclabs.rightkit.android.unlock.PromptFailure
import com.orthiclabs.rightkit.android.unlock.UnlockFailure
import com.orthiclabs.rightkit.android.unlock.VerifiedActivity

/** How a Credential Manager activity answers: a result or an exception in the intent, `RESULT_OK` and finish. */
@RequiresApi(34)
public abstract class ProviderActivity internal constructor() : VerifiedActivity() {
    protected open val engine: VaultEngine get() = vaultBinding.engine

    protected open fun privilegedAllowlist(): String = PrivilegedAllowlist.load(this, vaultBinding.allowlistAsset)

    internal abstract fun putCancel(result: Intent)

    internal abstract fun putUnknown(result: Intent)

    internal fun answer(put: (Intent) -> Unit) {
        val result = Intent()
        put(result)
        setResult(Activity.RESULT_OK, result)
        finish()
    }

    internal fun finishWithCancel() {
        answer { putCancel(it) }
    }

    internal fun finishWithUnknown() {
        answer { putUnknown(it) }
    }

    internal fun refuse(failure: UnlockFailure) {
        if (PromptFailure.isCancel(failure)) finishWithCancel() else finishWithUnknown()
    }
}

/** The exceptions of a get request. */
@RequiresApi(34)
public abstract class ProviderGetResultActivity internal constructor() : ProviderActivity() {
    internal override fun putCancel(result: Intent) {
        PendingIntentHandler.setGetCredentialException(result, GetCredentialCancellationException())
    }

    internal override fun putUnknown(result: Intent) {
        PendingIntentHandler.setGetCredentialException(result, GetCredentialUnknownException())
    }
}

/** The exceptions of a create request. */
@RequiresApi(34)
public abstract class ProviderCreateResultActivity internal constructor() : ProviderActivity() {
    internal override fun putCancel(result: Intent) {
        PendingIntentHandler.setCreateCredentialException(result, CreateCredentialCancellationException())
    }

    internal override fun putUnknown(result: Intent) {
        PendingIntentHandler.setCreateCredentialException(result, CreateCredentialUnknownException())
    }
}
