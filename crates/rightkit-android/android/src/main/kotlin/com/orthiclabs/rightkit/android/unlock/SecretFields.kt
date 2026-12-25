package com.orthiclabs.rightkit.android.unlock

import android.text.InputType
import android.view.View
import android.widget.EditText

/** The handling of a field a password or key is typed into. The text is a Java String and cannot be wiped. */
public object SecretFields {
    /** Masked, one line, not saved with the screen's state and not offered to Autofill. */
    public fun harden(field: EditText) {
        // Single line first: setSingleLine sets its own transformation, and the password input type then sets the mask.
        field.isSingleLine = true
        field.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        field.isSaveEnabled = false
        field.importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
    }

    /** The typed text, clearing the field at once. Empty when there is no field. */
    public fun take(field: EditText?): String = take({ field?.text?.toString() }, { field?.text?.clear() })

    internal fun take(read: () -> String?, clear: () -> Unit): String {
        val text = read().orEmpty()
        clear()
        return text
    }
}
