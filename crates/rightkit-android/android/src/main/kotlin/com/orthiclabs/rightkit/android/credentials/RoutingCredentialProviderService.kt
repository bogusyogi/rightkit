package com.orthiclabs.rightkit.android.credentials

import android.app.Activity
import android.app.PendingIntent
import android.content.Intent
import android.os.CancellationSignal
import android.os.OutcomeReceiver
import androidx.annotation.RequiresApi
import androidx.credentials.exceptions.ClearCredentialException
import androidx.credentials.exceptions.CreateCredentialException
import androidx.credentials.exceptions.CreateCredentialUnknownException
import androidx.credentials.exceptions.GetCredentialException
import androidx.credentials.provider.AuthenticationAction
import androidx.credentials.provider.BeginCreateCredentialRequest
import androidx.credentials.provider.BeginCreateCredentialResponse
import androidx.credentials.provider.BeginCreatePasswordCredentialRequest
import androidx.credentials.provider.BeginCreatePublicKeyCredentialRequest
import androidx.credentials.provider.BeginGetCredentialRequest
import androidx.credentials.provider.BeginGetCredentialResponse
import androidx.credentials.provider.BeginGetPasswordOption
import androidx.credentials.provider.BeginGetPublicKeyCredentialOption
import androidx.credentials.provider.CreateEntry
import androidx.credentials.provider.CredentialProviderService
import androidx.credentials.provider.ProviderClearCredentialStateRequest

/**
 * A provider that lists nothing while locked: a get request with a passkey or password option is answered with one unlock
 * action ([unlockActivity]); a create request for either with one entry ([createActivity]). It reads no request content.
 */
@RequiresApi(34)
public abstract class RoutingCredentialProviderService : CredentialProviderService() {
    protected abstract val unlockTitle: CharSequence

    protected abstract val createTitle: CharSequence

    protected abstract val createDescription: CharSequence

    protected abstract val unlockActivity: Class<out Activity>

    protected abstract val createActivity: Class<out Activity>

    override fun onBeginGetCredentialRequest(
        request: BeginGetCredentialRequest,
        cancellationSignal: CancellationSignal,
        callback: OutcomeReceiver<BeginGetCredentialResponse, GetCredentialException>,
    ) {
        val wanted = request.beginGetCredentialOptions.any {
            it is BeginGetPublicKeyCredentialOption || it is BeginGetPasswordOption
        }
        if (!wanted) {
            callback.onResult(BeginGetCredentialResponse())
            return
        }
        val unlock = AuthenticationAction(unlockTitle, activityIntent(unlockActivity, REQUEST_UNLOCK))
        callback.onResult(
            BeginGetCredentialResponse.Builder()
                .setAuthenticationActions(listOf(unlock))
                .build(),
        )
    }

    override fun onBeginCreateCredentialRequest(
        request: BeginCreateCredentialRequest,
        cancellationSignal: CancellationSignal,
        callback: OutcomeReceiver<BeginCreateCredentialResponse, CreateCredentialException>,
    ) {
        val supported = request is BeginCreatePublicKeyCredentialRequest ||
            request is BeginCreatePasswordCredentialRequest
        if (!supported) {
            callback.onError(CreateCredentialUnknownException("unsupported credential type"))
            return
        }
        val entry = CreateEntry.Builder(createTitle, activityIntent(createActivity, REQUEST_CREATE))
            .setDescription(createDescription)
            .build()
        callback.onResult(BeginCreateCredentialResponse.Builder().addCreateEntry(entry).build())
    }

    override fun onClearCredentialStateRequest(
        request: ProviderClearCredentialStateRequest,
        cancellationSignal: CancellationSignal,
        callback: OutcomeReceiver<Void?, ClearCredentialException>,
    ) {
        // No per-app sign-in state is kept.
        callback.onResult(null)
    }

    /**
     * A mutable PendingIntent to one of the app's own activities, by explicit component. Mutable because Credential
     * Manager adds the request to it; explicit so no other app can resolve it.
     */
    private fun activityIntent(target: Class<*>, requestCode: Int): PendingIntent =
        PendingIntent.getActivity(
            applicationContext,
            requestCode,
            Intent(applicationContext, target),
            PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

    private companion object {
        const val REQUEST_UNLOCK = 1
        const val REQUEST_CREATE = 2
    }
}
