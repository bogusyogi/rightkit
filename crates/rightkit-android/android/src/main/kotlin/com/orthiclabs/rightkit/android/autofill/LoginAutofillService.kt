package com.orthiclabs.rightkit.android.autofill

import android.app.Activity
import android.app.PendingIntent
import android.content.Intent
import android.os.CancellationSignal
import android.service.autofill.AutofillService
import android.service.autofill.Dataset
import android.service.autofill.FillCallback
import android.service.autofill.FillRequest
import android.service.autofill.FillResponse
import android.service.autofill.SaveCallback
import android.service.autofill.SaveInfo
import android.service.autofill.SaveRequest
import android.view.autofill.AutofillId
import android.widget.RemoteViews
import com.orthiclabs.rightkit.android.provider.CallerFacts
import com.orthiclabs.rightkit.android.provider.PrivilegedAllowlist
import com.orthiclabs.rightkit.android.provider.vaultBinding
import com.orthiclabs.rightkit.android.unlock.DeviceUnlockKey

/** The extras the service hands its auth activity. */
internal object AutofillExtras {
    const val PASSWORD_ID = "com.orthiclabs.rightkit.extra.PASSWORD_ID"
    const val USERNAME_ID = "com.orthiclabs.rightkit.extra.USERNAME_ID"
    const val PACKAGE = "com.orthiclabs.rightkit.extra.PACKAGE"
    const val WEB_ORIGIN = "com.orthiclabs.rightkit.extra.WEB_ORIGIN"
}

/**
 * A password Autofill service that lists nothing itself: a fill request is answered with one authenticated dataset whose
 * activity ([LoginAutofillAuthActivity]) verifies the person, so no username or site is shown before that. A save request
 * holds the values in [PendingSave] and starts [ConfirmSaveLoginActivity]. This service never holds a key.
 */
public abstract class LoginAutofillService : AutofillService() {
    /** The row shown for the dataset. */
    protected open fun presentation(): RemoteViews = RemoteViews(packageName, vaultBinding.autofillRow)

    protected abstract val authActivity: Class<out Activity>

    protected abstract val saveActivity: Class<out Activity>

    protected open fun isEnrolled(): Boolean = DeviceUnlockKey(this, vaultBinding.deviceUnlock).isEnrolled()

    protected open fun privilegedAllowlist(): String = PrivilegedAllowlist.load(this, vaultBinding.allowlistAsset)

    override fun onFillRequest(request: FillRequest, cancellationSignal: CancellationSignal, callback: FillCallback) {
        val structure = request.fillContexts.lastOrNull()?.structure
        val form = structure?.let { FormParser.parse(it) }
        if (form == null || !AutofillRules.mayOffer(form.packageName, packageName) { isEnrolled() }) {
            callback.onSuccess(null)
            return
        }
        val presentation = presentation()
        val authIntent = Intent(this, authActivity)
            .putExtra(AutofillExtras.PASSWORD_ID, form.passwordId)
            .putExtra(AutofillExtras.USERNAME_ID, form.usernameId)
            .putExtra(AutofillExtras.PACKAGE, form.packageName)
            .putExtra(AutofillExtras.WEB_ORIGIN, form.webOrigin)
        // Immutable and cancel-current: the extras are ours alone, and an old request's intent must not be reused.
        val sender = PendingIntent.getActivity(
            this,
            REQUEST_AUTH,
            authIntent,
            PendingIntent.FLAG_CANCEL_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        ).intentSender

        @Suppress("DEPRECATION")
        val dataset = Dataset.Builder(presentation).apply {
            form.usernameId?.let { setValue(it, null) }
            setValue(form.passwordId, null)
            setAuthentication(sender)
        }.build()

        val required: Array<AutofillId> = arrayOf(form.passwordId)
        val saveInfo = SaveInfo.Builder(SaveInfo.SAVE_DATA_TYPE_PASSWORD, required).apply {
            form.usernameId?.let { setOptionalIds(arrayOf(it)) }
        }.build()
        callback.onSuccess(FillResponse.Builder().addDataset(dataset).setSaveInfo(saveInfo).build())
    }

    override fun onSaveRequest(request: SaveRequest, callback: SaveCallback) {
        val structure = request.fillContexts.lastOrNull()?.structure
        val form = structure?.let { FormParser.parse(it) }
        if (form == null || !AutofillRules.maySave(form.packageName, packageName, form.password)) {
            callback.onFailure(null)
            return
        }
        val targetJson = CallerFacts.autofillTargetJson(
            packageManager, form.packageName, form.webOrigin, privilegedAllowlist(),
        )
        if (targetJson == null) {
            callback.onFailure(null)
            return
        }
        val title = AutofillRules.loginTitle(form.webOrigin, form.packageName)
        PendingSave.put(targetJson, title, form.username, form.password)
        val sender = PendingIntent.getActivity(
            this,
            REQUEST_SAVE,
            Intent(this, saveActivity),
            PendingIntent.FLAG_CANCEL_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        ).intentSender
        callback.onSuccess(sender)
    }

    private companion object {
        const val REQUEST_AUTH = 1
        const val REQUEST_SAVE = 2
    }
}
