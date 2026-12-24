import Foundation

#if canImport(Darwin)
/// The language an app shows instead of the system's, stored in its defaults.
public final class RightKitLanguageOverride: @unchecked Sendable {
    private let bundle: Bundle
    private let defaults: UserDefaults
    private let key: String
    private let didChange: Notification.Name
    private let localeOf: @Sendable (String) -> Locale?
    private let bundlesLock = NSLock()
    private var bundles: [String: Bundle] = [:]

    /// `locale` answers the locale of a stored choice, nil for one that means the system's.
    public init(bundle: Bundle, defaults: UserDefaults = .standard, key: String, didChange: Notification.Name,
                locale: @escaping @Sendable (String) -> Locale?) {
        self.bundle = bundle
        self.defaults = defaults
        self.key = key
        self.didChange = didChange
        localeOf = locale
    }

    public var locale: Locale { defaults.string(forKey: key).flatMap(localeOf) ?? .current }

    /// Stores the choice, or removes it for nil, and announces the change.
    public func choose(_ choice: String?) {
        if let choice {
            defaults.set(choice, forKey: key)
        } else {
            defaults.removeObject(forKey: key)
        }
        NotificationCenter.default.post(name: didChange, object: nil)
    }

    public func text(_ key: String.LocalizationValue, locale: Locale) -> String {
        guard let languageBundle = bundle(for: locale) else {
            return String(localized: LocalizedStringResource(
                key, locale: locale, bundle: .atURL(bundle.bundleURL)
            ))
        }
        return String(localized: key, bundle: languageBundle, locale: locale)
    }

    private func bundle(for locale: Locale) -> Bundle? {
        bundlesLock.lock()
        defer { bundlesLock.unlock() }
        if let hit = bundles[locale.identifier] { return hit }
        guard let name = Bundle.preferredLocalizations(
                  from: bundle.localizations, forPreferences: [locale.identifier]
              ).first,
              let url = bundle.url(forResource: name, withExtension: "lproj"),
              let resolved = Bundle(url: url)
        else { return nil }
        bundles[locale.identifier] = resolved
        return resolved
    }
}
#endif
