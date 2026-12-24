package com.orthiclabs.rightkit.android.autofill

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.service.autofill.Dataset
import android.view.autofill.AutofillId
import android.view.autofill.AutofillManager
import android.view.autofill.AutofillValue
import android.widget.RemoteViews
import androidx.core.content.IntentCompat
import com.orthiclabs.rightkit.android.provider.CallerFacts
import com.orthiclabs.rightkit.android.provider.VaultEngine
import com.orthiclabs.rightkit.android.provider.PrivilegedAllowlist
import com.orthiclabs.rightkit.android.provider.vaultBinding
import com.orthiclabs.rightkit.android.unlock.VerifiedActivity
import androidx.fragment.app.FragmentActivity

/**
 * The activity behind [LoginAutofillService]'s dataset. It checks the extras, resolves the target and runs
 * [FillController]; the app's subclass draws the chooser ([FillScreen.choose]) and says [FillScreen.noLogin].
 */
public abstract class LoginAutofillAuthActivity : VerifiedActivity(), FillScreen {
    private var usernameId: AutofillId? = null
    private lateinit var passwordId: AutofillId
    private var flow: FillController<FragmentActivity>? = null

    protected open val engine: VaultEngine get() = vaultBinding.engine

    protected abstract val fillPromptTitle: String

    /** The row of the filled dataset. */
    protected open fun presentation(): RemoteViews = RemoteViews(packageName, vaultBinding.autofillRow)

    protected open fun privilegedAllowlist(): String = PrivilegedAllowlist.load(this, vaultBinding.allowlistAsset)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val password = IntentCompat.getParcelableExtra(intent, AutofillExtras.PASSWORD_ID, AutofillId::class.java)
        val target = intent.getStringExtra(AutofillExtras.PACKAGE)
        if (password == null || target == null) {
            cancel()
            return
        }
        passwordId = password
        usernameId = IntentCompat.getParcelableExtra(intent, AutofillExtras.USERNAME_ID, AutofillId::class.java)
        val targetJson = CallerFacts.autofillTargetJson(
            packageManager,
            target,
            intent.getStringExtra(AutofillExtras.WEB_ORIGIN),
            privilegedAllowlist(),
        )
        if (targetJson == null) {
            cancel()
            return
        }
        val controller = FillController<FragmentActivity>(
            device = unlockDevice,
            activity = this,
            threads = threads,
            list = { key -> engine.listLogins(key, targetJson) },
            reveal = { key, itemId -> engine.revealLogin(key, itemId, targetJson) },
            screen = this,
        )
        flow = controller
        controller.start(
            title = fillPromptTitle,
            negative = promptNegative,
            onFailure = { failure ->
                explain(failure)
                cancel()
            },
        )
    }

    override fun onDestroy() {
        flow?.close()
        super.onDestroy()
    }

    override fun fill(username: String, password: String) {
        val presentation = presentation()

        @Suppress("DEPRECATION")
        val dataset = Dataset.Builder(presentation).apply {
            usernameId?.let { setValue(it, AutofillValue.forText(username), presentation) }
            setValue(passwordId, AutofillValue.forText(password), presentation)
        }.build()
        setResult(
            Activity.RESULT_OK,
            Intent().putExtra(AutofillManager.EXTRA_AUTHENTICATION_RESULT, dataset),
        )
        finish()
    }

    override fun cancel() {
        setResult(Activity.RESULT_CANCELED)
        finish()
    }
}
