package com.orthiclabs.rightkit.android.credentials

import android.app.Activity
import android.app.PendingIntent
import android.content.Intent
import android.os.Bundle
import androidx.annotation.RequiresApi
import androidx.credentials.provider.BeginGetCredentialRequest
import androidx.credentials.provider.BeginGetCredentialResponse
import androidx.credentials.provider.BeginGetPasswordOption
import androidx.credentials.provider.BeginGetPublicKeyCredentialOption
import androidx.credentials.provider.CallingAppInfo
import androidx.credentials.provider.CredentialEntry
import androidx.credentials.provider.PasswordCredentialEntry
import androidx.credentials.provider.PendingIntentHandler
import androidx.credentials.provider.PublicKeyCredentialEntry
import com.orthiclabs.rightkit.android.provider.CredentialEntryIds
import com.orthiclabs.rightkit.android.provider.CredentialListing
import com.orthiclabs.rightkit.android.provider.PasskeyCeremony

/**
 * The activity behind the unlock action: verifies the person, lists what may answer the request and returns the entries.
 * Each entry carries only an id and a kind; choosing one starts [entryActivity], which verifies the person again.
 */
@RequiresApi(34)
public abstract class ProviderUnlockActivity : ProviderGetResultActivity() {
    protected abstract val unlockPromptTitle: String

    /** Shown for a login that has neither a username nor a title. */
    protected abstract val fallbackLoginName: String

    protected abstract val entryActivity: Class<out Activity>

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val request = PendingIntentHandler.retrieveBeginGetCredentialRequest(intent)
        val appInfo = request?.callingAppInfo
        if (request == null || appInfo == null) {
            finishWithUnknown()
            return
        }
        val allowlist = privilegedAllowlist()
        verify(
            title = unlockPromptTitle,
            subtitle = null,
            call = { key -> entriesFor(request, appInfo, allowlist, key) },
            onResult = { returnEntries(it) },
            onFailure = { refuse(it) },
        )
    }

    private fun returnEntries(entries: List<CredentialEntry>) {
        answer {
            PendingIntentHandler.setBeginGetCredentialResponse(
                it,
                BeginGetCredentialResponse.Builder().setCredentialEntries(entries).build(),
            )
        }
    }

    /** Off the main thread: the network (assetlinks) and the vault file. */
    private fun entriesFor(
        request: BeginGetCredentialRequest,
        appInfo: CallingAppInfo,
        allowlist: String,
        key: ByteArray,
    ): List<CredentialEntry> {
        val entries = mutableListOf<CredentialEntry>()
        val caller = ProviderCallers.of(appInfo, allowlist)
        for (option in request.beginGetCredentialOptions) {
            when (option) {
                is BeginGetPublicKeyCredentialOption -> {
                    val rows = CredentialListing.passkeys(
                        caller = caller,
                        requestJson = option.requestJson,
                        relyingParty = { json -> engine.relyingParty(PasskeyCeremony.PURPOSE_GET, json) },
                        list = { callerJson -> engine.listPasskeys(key, callerJson, option.requestJson) },
                    )
                    for (row in rows) {
                        val intent = entryIntent(CredentialEntryIds.KIND_PASSKEY, row.credentialId)
                        entries += PublicKeyCredentialEntry.Builder(this, row.userName, intent, option)
                            .setDisplayName(row.displayName)
                            .build()
                    }
                }
                is BeginGetPasswordOption -> {
                    val rows = CredentialListing.logins(caller, fallbackLoginName) { targetJson ->
                        engine.listLogins(key, targetJson)
                    }
                    for (row in rows) {
                        val intent = entryIntent(CredentialEntryIds.KIND_PASSWORD, row.id)
                        entries += PasswordCredentialEntry.Builder(this, row.userName, intent, option).build()
                    }
                }
                else -> Unit
            }
        }
        return entries
    }

    /** Explicit component; mutable because Credential Manager adds the request to it. */
    private fun entryIntent(kind: String, id: String): PendingIntent {
        val intent = Intent(this, entryActivity)
            .putExtra(CredentialEntryIds.EXTRA_KIND, kind)
            .putExtra(CredentialEntryIds.EXTRA_ID, id)
        return PendingIntent.getActivity(
            this,
            CredentialEntryIds.requestCode(kind, id),
            intent,
            PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }
}
