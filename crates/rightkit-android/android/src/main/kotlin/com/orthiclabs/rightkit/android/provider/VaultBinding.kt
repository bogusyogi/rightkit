package com.orthiclabs.rightkit.android.provider

import android.content.Context
import androidx.annotation.LayoutRes
import androidx.annotation.StringRes
import com.orthiclabs.rightkit.android.unlock.DeviceUnlockConfig
import com.orthiclabs.rightkit.android.vault.NativeVaultEngine

/**
 * What every provider, autofill and launcher class of one app shares, said once. The system creates those classes, so they
 * read it from the Application. The values are the app's: [deviceUnlock] is what an enrolment was made with, [allowlistAsset]
 * the privileged-browser list it ships, [autofillRow] the layout of its Autofill row.
 */
public class VaultBinding(
    public val deviceUnlock: DeviceUnlockConfig,
    public val allowlistAsset: String,
    @param:StringRes public val promptNegative: Int,
    @param:StringRes public val notSetUpMessage: Int,
    @param:LayoutRes public val autofillRow: Int,
    public val engine: VaultEngine = NativeVaultEngine,
)

/** Implemented by the app's Application. */
public interface VaultBound {
    public val vaultBinding: VaultBinding
}

/** The app's [VaultBinding]. A class that overrides every member it would default never asks. */
public val Context.vaultBinding: VaultBinding
    get() = (applicationContext as? VaultBound)?.vaultBinding ?: error("the Application does not implement VaultBound")
