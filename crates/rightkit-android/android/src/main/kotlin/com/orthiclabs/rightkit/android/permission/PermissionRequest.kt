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
        /**
         * [caller] names the asking screen. It differs between screens alive at once, or the later one takes
         * the earlier one's answer, and stays the same when a screen is recreated, so a saved answer reaches it.
         */
        public fun register(
            context: Context,
            registry: ActivityResultRegistry,
            permission: String,
            caller: String,
            onState: (PermissionState) -> Unit,
        ): PermissionRequest = register(
            held = context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED,
            permission = permission,
            caller = caller,
            onState = onState,
        ) { key, answer ->
            val launcher = registry.register(key, ActivityResultContracts.RequestPermission()) { answer(it) }
            Launcher(launch = { launcher.launch(permission) }, release = { launcher.unregister() })
        }

        internal fun register(
            held: Boolean,
            permission: String,
            caller: String,
            onState: (PermissionState) -> Unit,
            connect: (key: String, answer: (Boolean) -> Unit) -> Launcher,
        ): PermissionRequest {
            // An answer saved across a recreated activity arrives during register, before the request exists.
            var request: PermissionRequest? = null
            var early: Boolean? = null
            val launcher = connect("rightkit.permission:$caller:$permission") { allowed ->
                request?.answered(allowed) ?: run { early = allowed }
            }
            val made = PermissionRequest(held, launcher.launch, launcher.release, onState)
            request = made
            early?.let(made::answered)
            return made
        }
    }

    internal class Launcher(val launch: () -> Unit, val release: () -> Unit)
}
