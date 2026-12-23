package com.orthiclabs.rightkit.android.credentials

import android.os.Bundle
import androidx.annotation.RequiresApi
import androidx.credentials.GetCredentialResponse
import androidx.credentials.GetPublicKeyCredentialOption
import androidx.credentials.PasswordCredential
import androidx.credentials.PublicKeyCredential
import androidx.credentials.provider.PendingIntentHandler
import androidx.credentials.provider.ProviderGetCredentialRequest
import com.orthiclabs.rightkit.android.provider.CredentialEntryIds
import com.orthiclabs.rightkit.android.provider.PasskeyCeremony
import com.orthiclabs.rightkit.android.provider.RevealedLogin

/**
 * The activity behind one entry the person chose. The caller is checked before the prompt; the person is verified for this
 * request; one native call decides the caller again and signs or reveals.
 */
@RequiresApi(34)
public abstract class ProviderGetActivity : ProviderGetResultActivity() {
    protected abstract val signInPromptTitle: String

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val request = PendingIntentHandler.retrieveProviderGetCredentialRequest(intent)
        val kind = intent.getStringExtra(CredentialEntryIds.EXTRA_KIND)
        val id = intent.getStringExtra(CredentialEntryIds.EXTRA_ID)
        if (request == null || id.isNullOrEmpty()) {
            finishWithUnknown()
            return
        }
        val allowlist = privilegedAllowlist()
        when (kind) {
            CredentialEntryIds.KIND_PASSKEY -> startPasskey(request, id, allowlist)
            CredentialEntryIds.KIND_PASSWORD -> startPassword(request, id, allowlist)
            else -> finishWithUnknown()
        }
    }

    private fun startPasskey(request: ProviderGetCredentialRequest, credentialId: String, allowlist: String) {
        val appInfo = request.callingAppInfo
        val option = request.credentialOptions.filterIsInstance<GetPublicKeyCredentialOption>().firstOrNull()
        if (option == null) {
            finishWithUnknown()
            return
        }
        val requestJson = option.requestJson
        PasskeyCeremony.run(
            threads = threads,
            prepare = {
                ProviderCallers.prepare(
                    engine, appInfo, allowlist, PasskeyCeremony.PURPOSE_GET, requestJson, option.clientDataHash,
                )
            },
            verify = { call, onAnswer -> verify(signInPromptTitle, null, call, onAnswer, { refuse(it) }) },
            sign = { key, callerJson, proof ->
                engine.getAssertion(key, callerJson, requestJson, credentialId, proof)
            },
            deliver = { responseJson -> deliver(GetCredentialResponse(PublicKeyCredential(responseJson))) },
            unknown = { finishWithUnknown() },
        )
    }

    private fun startPassword(request: ProviderGetCredentialRequest, itemId: String, allowlist: String) {
        val targetJson = ProviderCallers.of(request.callingAppInfo, allowlist).targetJson()
        verify(
            title = signInPromptTitle,
            subtitle = null,
            call = { key -> engine.revealLogin(key, itemId, targetJson) },
            onResult = { revealed ->
                val login = RevealedLogin.of(revealed)
                if (login == null) {
                    finishWithUnknown()
                } else {
                    deliver(GetCredentialResponse(PasswordCredential(login.username, login.password)))
                }
            },
            onFailure = { refuse(it) },
        )
    }

    private fun deliver(response: GetCredentialResponse) {
        answer { PendingIntentHandler.setGetCredentialResponse(it, response) }
    }
}
