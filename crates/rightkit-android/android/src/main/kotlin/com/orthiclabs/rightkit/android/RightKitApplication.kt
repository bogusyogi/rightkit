package com.orthiclabs.rightkit.android

import android.app.Application
import android.util.Log

/**
 * Initialises the Rust bridge once per process, before any service or activity runs. A service the system starts has no main
 * app alive, so this is the only place that can guarantee the library is ready on a cold start.
 *
 * A failed init is logged and the process carries on: native calls then answer `not_initialised` (or fail to link) and the
 * callers refuse, which is the safe outcome.
 */
public abstract class RightKitApplication : Application() {
    /** The app's one cdylib, without `lib` and `.so`. */
    protected abstract val libraryName: String

    protected abstract val logTag: String

    /** Enables the logcat sink. Leave it off in release builds. */
    protected open val debugLogging: Boolean get() = false

    protected open val missingLibraryMessage: String get() = "native library missing"

    override fun onCreate() {
        super.onCreate()
        startBridge(
            init = { RightKit.init(this, debugLogging = debugLogging, libraryName = libraryName) },
            log = { Log.e(logTag, it) },
            missingLibraryMessage = missingLibraryMessage,
        )
    }
}

/** Runs [init]; the two failures it can have are logged, an init failure by its code only. */
internal fun startBridge(init: () -> Unit, log: (String) -> Unit, missingLibraryMessage: String) {
    try {
        init()
    } catch (e: RightKit.InitException) {
        log("native bridge init failed, code ${e.code}")
    } catch (e: UnsatisfiedLinkError) {
        log(missingLibraryMessage)
    }
}
