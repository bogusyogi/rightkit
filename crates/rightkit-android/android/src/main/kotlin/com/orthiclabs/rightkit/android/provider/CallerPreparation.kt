package com.orthiclabs.rightkit.android.provider

/** What the early check decided about a caller. [Accepted.links] is the fetched assetlinks text, or null for a privileged browser. */
public sealed interface CallerDecision {
    public object Refused : CallerDecision

    public data class Accepted(public val links: String?) : CallerDecision
}

/**
 * The early refusal that spares the person a prompt which must end in a refusal. The platform's own check and the signing service
 * decide again in the same call that signs; nothing here is trusted over that.
 */
public object CallerPreparation {
    /**
     * Decides whether a caller may go on to the prompt:
     *  - for a privileged browser ([privileged]: the framework resolved an origin against the allowlist): accepted with no links;
     *  - for every other app: the relying party must be readable ([relyingPartyId]), its assetlinks file must be fetched
     *    ([fetchLinks]), the app must have exactly one signing certificate ([signerDigests]), and that package and certificate
     *    must be listed ([bindingOf]).
     *
     * Blocking when not privileged ([fetchLinks] is a network call): call off the main thread. The lambdas are read only on the
     * path that needs them.
     */
    public fun decide(
        privileged: Boolean,
        packageName: String,
        relyingPartyId: () -> String?,
        signerDigests: () -> List<String>,
        bindingOf: (links: String, packageName: String, signerDigest: String) -> Boolean,
        fetchLinks: (String) -> String? = { rpId -> AssetLinks.fetch(rpId) },
    ): CallerDecision {
        if (privileged) return CallerDecision.Accepted(links = null)
        val rpId = relyingPartyId() ?: return CallerDecision.Refused
        val links = fetchLinks(rpId) ?: return CallerDecision.Refused
        val signer = signerDigests().singleOrNull() ?: return CallerDecision.Refused
        if (!bindingOf(links, packageName, signer)) return CallerDecision.Refused
        return CallerDecision.Accepted(links = links)
    }
}
