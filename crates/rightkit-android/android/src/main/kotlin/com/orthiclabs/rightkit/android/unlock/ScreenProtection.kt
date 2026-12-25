package com.orthiclabs.rightkit.android.unlock

import android.app.Dialog
import android.view.Window
import android.view.WindowManager

/**
 * Keeps a window out of screenshots, screen recordings and the recents thumbnail. The library's activities protect their own
 * window. A dialog has a window of its own that does not inherit this, so show one with [show].
 */
public object ScreenProtection {
    public fun protect(window: Window): Unit = protect { flag -> window.addFlags(flag) }

    internal fun protect(addFlags: (Int) -> Unit) {
        addFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }

    /** Protects [dialog] and then shows it. */
    public fun show(dialog: Dialog) {
        protect(checkNotNull(dialog.window) { "a dialog without a window" })
        dialog.show()
    }
}
