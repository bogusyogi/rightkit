import SwiftUI

extension ExternalSchemeConsentStore {
    /// Opens `url` once the person allows it, or at once when it needs no consent or a remembered choice allows it.
    public func open(_ url: URL, origin: String?, using opener: @MainActor (URL) -> Void) async {
        if await resolve(for: url, origin: origin) { opener(url) }
    }
}

extension View {
    /// Asks the `ExternalSchemeConsentStore` in the environment before a link inside opens another app. Links
    /// that need no consent go to the system. `origin` tells the person where the link came from.
    public func externalLinksNeedConsent(origin: String) -> some View {
        modifier(ExternalLinkConsent(origin: origin))
    }
}

private struct ExternalLinkConsent: ViewModifier {
    let origin: String
    @Environment(ExternalSchemeConsentStore.self) private var store
    @Environment(\.openURL) private var openURL

    func body(content: Content) -> some View {
        content.environment(\.openURL, OpenURLAction { url in
            guard store.classifier.requiresExternalConsent(url) else { return .systemAction }
            Task { @MainActor in
                await store.open(url, origin: origin) { openURL($0) }
            }
            return .handled
        })
    }
}
