package com.orthiclabs.rightkit.android.dictation

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.LifecycleOwner

/** Whether this app holds `RECORD_AUDIO` now. */
fun Context.hasRecordPermission(): Boolean =
    checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

/** Puts [text] on the clipboard as plain text under the host's [label]. */
fun Context.copyPlainText(label: String, text: String) {
    val clipboard = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    clipboard.setPrimaryClip(ClipData.newPlainText(label, text))
}

/** Requests a recording when [intent] carries the host's boolean [extra]. */
fun DictationController.requestRecordFrom(intent: Intent?, extra: String) {
    if (intent?.getBooleanExtra(extra, false) == true) requestRecord()
}

/**
 * Forwards [owner]'s resume and stop to this controller. The returned call stops following and closes
 * the controller.
 */
fun DictationController.follow(owner: LifecycleOwner): () -> Unit {
    val observer = LifecycleEventObserver { _, event ->
        if (event == Lifecycle.Event.ON_RESUME) onResume()
        if (event == Lifecycle.Event.ON_STOP) onStop()
    }
    owner.lifecycle.addObserver(observer)
    return {
        owner.lifecycle.removeObserver(observer)
        close()
    }
}
