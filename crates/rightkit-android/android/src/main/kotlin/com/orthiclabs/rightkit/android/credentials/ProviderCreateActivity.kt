package com.orthiclabs.rightkit.android.credentials

import android.os.Bundle
import androidx.annotation.RequiresApi
import androidx.credentials.CreateCredentialResponse
import androidx.credentials.CreatePasswordRequest
import androidx.credentials.CreatePasswordResponse
import androidx.credentials.CreatePublicKeyCredentialRequest
import androidx.credentials.CreatePublicKeyCredentialResponse
import androidx.credentials.provider.CallingAppInfo
import androidx.credentials.provider.PendingIntentHandler
import com.orthiclabs.rightkit.android.autofill.AutofillRules
import com.orthiclabs.rightkit.android.provider.PasskeyCeremony

/**
 * The activity behind the create entry. A passkey is checked, verified, stored and only then returned; a password is saved
 * as a new login bound to the page or the calling app, never an overwrite.
 */
@RequiresApi(34)
public abstract class ProviderCreateActivity : ProviderCreateResultActivity() {
    protected abstract val createPasskeyPromptTitle: String

    protected abstract val savePasswordPromptTitle: String

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val request = PendingIntentHandler.retrieveProviderCreateCredentialRequest(intent)
        if (request == null) {
            finishWithUnknown()
            return
        }
        val appInfo = request.callingAppInfo
        val allowlist = privilegedAllowlist()
        when (val calling = request.callingRequest) {
            is CreatePublicKeyCredentialRequest ->
                createPasskey(appInfo, allowlist, calling.requestJson, calling.clientDataHash)
            is CreatePasswordRequest -> savePassword(appInfo, allowlist, calling.id, calling.password)
            else -> finishWithUnknown()
        }
    }

    private fun createPasskey(
        appInfo: CallingAppInfo,
        allowlist: String,
        requestJson: String,
        clientDataHash: ByteArray?,
    ) {
        PasskeyCeremony.run(
            threads = threads,
            prepare = {
                ProviderCallers.prepare(
                    engine, appInfo, allowlist, PasskeyCeremony.PURPOSE_CREATE, requestJson, clientDataHash,
                )
            },
            verify = { call, onAnswer ->
                verify(createPasskeyPromptTitle, null, call, onAnswer, { refuse(it) })
            },
            sign = { key, callerJson, proof -> engine.createPasskey(key, callerJson, requestJson, proof) },
            deliver = { responseJson -> deliver(CreatePublicKeyCredentialResponse(responseJson)) },
            unknown = { finishWithUnknown() },
        )
    }

    private fun savePassword(appInfo: CallingAppInfo, allowlist: String, username: String, password: String) {
        val caller = ProviderCallers.of(appInfo, allowlist)
        val targetJson = caller.targetJson()
        val title = AutofillRules.loginTitle(caller.privilegedOrigin, caller.packageName)
        verify(
            title = savePasswordPromptTitle,
            subtitle = null,
            call = { key -> engine.saveLogin(key, targetJson, title, username, password) },
            onResult = { saved ->
                if (saved.ok) deliver(CreatePasswordResponse()) else finishWithUnknown()
            },
            onFailure = { refuse(it) },
        )
    }

    private fun deliver(response: CreateCredentialResponse) {
        answer { PendingIntentHandler.setCreateCredentialResponse(it, response) }
    }
}
