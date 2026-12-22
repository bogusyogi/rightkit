package com.orthiclabs.rightkit.android.autofill

import android.app.assist.AssistStructure
import android.text.InputType
import android.view.View
import android.view.autofill.AutofillId

/**
 * What the autofill service learned from one screen: where the password field is, the username field if there is one, the
 * foreground app, and the page the app reports (if it reports one).
 *
 * Rules, each a guard against filling the wrong thing:
 *  - Only visible fields are considered ("never fill hidden fields").
 *  - A page is reported as an https origin only when the app reports the scheme `https`. A domain reported with any other
 *    scheme (or none) makes the whole form unusable ([FormParser.parse] returns null): an insecure or unknown page is not
 *    filled.
 *  - The page is a claim by the foreground app, not a fact. The caller decides whether to believe it, against its own allowlist.
 *  - The package comes from `AssistStructure.activityComponent`, which the system fills in.
 *  - Bounded: at most [FormParser] MAX_NODES nodes and MAX_DEPTH levels are walked.
 */
public class ParsedForm(
    public val packageName: String,
    public val webOrigin: String?,
    public val usernameId: AutofillId?,
    public val passwordId: AutofillId,
    /** The current text of the fields, for a save request. Empty on a fill request. */
    public val username: String,
    public val password: String,
)

/** The page the foreground app reports: none, an https origin, or a domain under another scheme, which refuses the form. */
public sealed interface PageOrigin {
    public object None : PageOrigin

    public class Https(public val origin: String) : PageOrigin

    public object Refused : PageOrigin
}

/**
 * The page rule. No domain means no page. A domain reported under any scheme other than `https` is [PageOrigin.Refused]. Pure.
 */
public fun pageOriginOf(domain: String?, scheme: String?): PageOrigin =
    when {
        domain.isNullOrEmpty() -> PageOrigin.None
        scheme != "https" -> PageOrigin.Refused
        else -> PageOrigin.Https("https://$domain")
    }

/**
 * Whether a field is a password field: by a password autofill hint, by a password input type, or by an HTML `input` of type
 * password. Pure over what the framework reports for the field.
 */
public fun isPasswordField(
    hints: List<String>?,
    inputType: Int,
    htmlTag: String?,
    htmlAttributes: List<Pair<String, String>>?,
): Boolean {
    if (hints?.any { it == View.AUTOFILL_HINT_PASSWORD } == true) return true
    val cls = inputType and InputType.TYPE_MASK_CLASS
    val variation = inputType and InputType.TYPE_MASK_VARIATION
    if (cls == InputType.TYPE_CLASS_TEXT &&
        (
            variation == InputType.TYPE_TEXT_VARIATION_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD ||
                variation == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
            )
    ) {
        return true
    }
    if (cls == InputType.TYPE_CLASS_NUMBER && variation == InputType.TYPE_NUMBER_VARIATION_PASSWORD) return true
    if (htmlTag == null || !"input".equals(htmlTag, ignoreCase = true)) return false
    return htmlAttributes?.any { it.first == "type" && "password".equals(it.second, ignoreCase = true) } == true
}

public object FormParser {
    private const val MAX_NODES = 5_000
    private const val MAX_DEPTH = 64

    /** The form of [structure], or null when it has no password field, no package, or a page that is not https. */
    public fun parse(structure: AssistStructure): ParsedForm? {
        val packageName = structure.activityComponent?.packageName ?: return null
        val walk = Walk()
        for (i in 0 until structure.windowNodeCount) {
            walk.visit(structure.getWindowNodeAt(i).rootViewNode, 0)
        }
        val password = walk.password ?: return null
        val origin = when (val page = pageOriginOf(walk.webDomain, walk.webScheme)) {
            PageOrigin.Refused -> return null
            is PageOrigin.Https -> page.origin
            PageOrigin.None -> null
        }
        return ParsedForm(
            packageName = packageName,
            webOrigin = origin,
            usernameId = walk.username?.first,
            passwordId = password.first,
            username = walk.username?.second.orEmpty(),
            password = password.second,
        )
    }

    private class Walk {
        var username: Pair<AutofillId, String>? = null
        var password: Pair<AutofillId, String>? = null
        var webDomain: String? = null
        var webScheme: String? = null
        private var lastText: Pair<AutofillId, String>? = null
        private var count = 0

        fun visit(node: AssistStructure.ViewNode, depth: Int) {
            if (depth > MAX_DEPTH || ++count > MAX_NODES) return
            if (webDomain == null && !node.webDomain.isNullOrEmpty()) {
                webDomain = node.webDomain
                webScheme = node.webScheme
            }
            val id = node.autofillId
            if (id != null && node.visibility == View.VISIBLE && node.autofillType == View.AUTOFILL_TYPE_TEXT) {
                val text = node.autofillValue?.takeIf { it.isText }?.textValue?.toString().orEmpty()
                if (isPassword(node)) {
                    if (password == null) {
                        password = id to text
                        // Without a hint, the text field just before the password field is the username.
                        if (username == null) username = lastText
                    }
                } else if (hasUsernameHint(node)) {
                    if (username == null) username = id to text
                } else {
                    lastText = id to text
                }
            }
            for (i in 0 until node.childCount) visit(node.getChildAt(i), depth + 1)
        }

        private fun hasUsernameHint(node: AssistStructure.ViewNode): Boolean {
            val hints = node.autofillHints ?: return false
            return hints.any { it == View.AUTOFILL_HINT_USERNAME || it == View.AUTOFILL_HINT_EMAIL_ADDRESS }
        }

        private fun isPassword(node: AssistStructure.ViewNode): Boolean =
            isPasswordField(
                hints = node.autofillHints?.toList(),
                inputType = node.inputType,
                htmlTag = node.htmlInfo?.tag,
                // The framework's pairs are android.util.Pair; the rule takes kotlin.Pair.
                htmlAttributes = node.htmlInfo?.attributes?.map { it.first to it.second },
            )
    }
}
