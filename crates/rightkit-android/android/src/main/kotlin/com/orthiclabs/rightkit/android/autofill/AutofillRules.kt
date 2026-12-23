package com.orthiclabs.rightkit.android.autofill

/** When an Autofill service offers or saves a login, and what a saved login is called. */
public object AutofillRules {
    /** Never the provider into itself, and nothing to offer before the device is set up. */
    public fun mayOffer(targetPackage: String, ownPackage: String, isEnrolled: () -> Boolean): Boolean =
        targetPackage != ownPackage && isEnrolled()

    /** Never the provider's own forms, and only with a password. */
    public fun maySave(targetPackage: String, ownPackage: String, password: String): Boolean =
        password.isNotEmpty() && targetPackage != ownPackage

    /** The title of a saved login is only a label: the page host or the package name, never a value the app chose. */
    public fun loginTitle(webOrigin: String?, packageName: String): String =
        webOrigin?.removePrefix("https://") ?: packageName

    /** How one saved login is named to the person: its title, with the username when there is one. Never the password. */
    public fun loginLabel(title: String, username: String): String =
        if (username.isBlank()) title else "$title ($username)"
}
