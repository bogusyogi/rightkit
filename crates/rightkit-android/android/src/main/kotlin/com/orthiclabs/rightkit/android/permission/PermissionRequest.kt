package com.orthiclabs.rightkit.android.permission

import android.content.Context
import android.content.pm.PackageManager
import androidx.activity.result.ActivityResultRegistry
import androidx.activity.result.contract.ActivityResultContracts

/** Where one runtime permission stands: held, or refused when it was last asked for. */
public data class PermissionState(public val granted: Boolean, public val denied: Boolean = false)

/**
 * One runtime permission a screen needs. Use it from the main thread; [onState] is called when an answer
 * arrives. Call [close] when the screen goes away.
 */
public class PermissionRequest internal constructor(
    held: Boolean,
    private val launch: () -> Unit,
    private val release: () -> Unit,
    private val onState: (PermissionState) -> Unit,
) {
    public var state: PermissionState = PermissionState(granted = held)
        private set(value) {
            field = value
            onState(value)
        }

    public fun askIfMissing() {
        if (!state.granted) ask()
    }

    public fun ask() {
        launch()
    }

    public fun close() {
        release()
    }

    internal fun answered(allowed: Boolean) {
        state = PermissionState(granted = allowed, denied = !allowed)
    }

    public companion object {
        public fun register(
            context: Context,
            registry: ActivityResultRegistry,
            permission: String,
            onState: (PermissionState) -> Unit,
        ): PermissionRequest {
            // An answer saved across a recreated activity arrives during register, before the request exists.
            var request: PermissionRequest? = null
            var early: Boolean? = null
            val launcher = registry.register(
                "rightkit.permission:$permission",
                ActivityResultContracts.RequestPermission(),
            ) { allowed -> request?.answered(allowed) ?: run { early = allowed } }
            val made = PermissionRequest(
                held = context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED,
                launch = { launcher.launch(permission) },
                release = { launcher.unregister() },
                onState = onState,
            )
            request = made
            early?.let(made::answered)
            return made
        }
    }
}
