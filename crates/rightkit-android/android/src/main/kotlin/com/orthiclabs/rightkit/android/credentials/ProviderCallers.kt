package com.orthiclabs.rightkit.android.credentials

import androidx.annotation.RequiresApi
import androidx.credentials.provider.CallingAppInfo
import com.orthiclabs.rightkit.android.provider.CallerDecision
import com.orthiclabs.rightkit.android.provider.CallerFacts
import com.orthiclabs.rightkit.android.provider.CallerPreparation
import com.orthiclabs.rightkit.android.provider.CallingApp
import com.orthiclabs.rightkit.android.provider.VaultEngine

/** The system's facts about a Credential Manager caller. */
@RequiresApi(34)
public object ProviderCallers {
    /** The privileged origin is null unless the caller's package and signing certificate are on [allowlist]. */
    public fun of(appInfo: CallingAppInfo, allowlist: String): CallingApp =
        CallingApp(
            packageName = appInfo.packageName,
            signerDigests = CallerFacts.signerDigests(appInfo.signingInfo),
            privilegedOrigin = CallerFacts.privilegedOrigin { appInfo.getOrigin(allowlist) },
        )

    /**
     * The caller JSON for a signature or a creation, or null when the caller is refused before the prompt. Rust decides
     * again in the call that signs. Blocking (network): call off the main thread.
     */
    public fun prepare(
        engine: VaultEngine,
        appInfo: CallingAppInfo,
        allowlist: String,
        purpose: Int,
        requestJson: String,
        clientDataHash: ByteArray?,
    ): String? {
        val caller = of(appInfo, allowlist)
        val decision = CallerPreparation.decideFromAnswers(
            privileged = caller.privilegedOrigin != null,
            packageName = caller.packageName,
            relyingParty = { engine.relyingParty(purpose, requestJson) },
            signerDigests = { caller.signerDigests },
            appBinding = { links, packageName, signer -> engine.decideAppBinding(links, packageName, signer) },
        )
        val accepted = decision as? CallerDecision.Accepted ?: return null
        return caller.callerJson(clientDataHash, accepted.links)
    }
}
