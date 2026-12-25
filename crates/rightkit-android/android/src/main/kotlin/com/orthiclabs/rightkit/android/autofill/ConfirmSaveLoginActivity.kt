package com.orthiclabs.rightkit.android.autofill

import android.app.Activity
import android.os.Bundle
import com.orthiclabs.rightkit.android.provider.VaultEngine
import com.orthiclabs.rightkit.android.provider.vaultBinding
import com.orthiclabs.rightkit.android.unlock.VerifiedActivity

/**
 * The confirmation behind an Autofill save request: the waiting login is taken once, the app's subclass asks the person
 * ([confirm]), and on "save" the person is verified before one new item is written.
 */
public abstract class ConfirmSaveLoginActivity : VerifiedActivity() {
    protected open val engine: VaultEngine get() = vaultBinding.engine

    protected abstract val savePromptTitle: String

    protected abstract val saveFailedMessage: String

    /** Shows [label] (never the password). Show a dialog with `ScreenProtection.show`. Exactly one of [onSave] and [onDismiss] is to be called. */
    protected abstract fun confirm(label: String, onSave: () -> Unit, onDismiss: () -> Unit)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val entry = PendingSave.take()
        if (entry == null) {
            finish()
            return
        }
        confirm(AutofillRules.loginLabel(entry.title, entry.username), { verifyAndSave(entry) }, { finish() })
    }

    private fun verifyAndSave(entry: PendingSaveSlot.Entry) {
        verify(
            title = savePromptTitle,
            subtitle = entry.title,
            call = { key -> engine.saveLogin(key, entry.targetJson, entry.title, entry.username, entry.password) },
            onResult = { answer ->
                if (answer.ok) {
                    setResult(Activity.RESULT_OK)
                } else {
                    tell(saveFailedMessage)
                    setResult(Activity.RESULT_CANCELED)
                }
                finish()
            },
            onFailure = { finish() },
        )
    }
}
