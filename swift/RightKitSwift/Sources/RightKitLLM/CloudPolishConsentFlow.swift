/// When cloud AI polish must ask before it is turned on. `cloud` is nil for a choice that keeps the
/// text on the device. The host shows the question and holds the provider being asked about.
public struct CloudPolishConsentFlow<Provider> {
    public enum ToggleDecision {
        case ignore
        case disable
        case enable
        case ask(Provider)
    }

    private let hasConsent: (Provider) -> Bool

    public init(hasConsent: @escaping (Provider) -> Bool) {
        self.hasConsent = hasConsent
    }

    /// The user moved the AI polish switch. A user without the entitlement changes nothing.
    public func toggle(to enabled: Bool, entitled: Bool, cloud: Provider?) -> ToggleDecision {
        guard entitled else { return .ignore }
        guard enabled else { return .disable }
        guard let cloud, !hasConsent(cloud) else { return .enable }
        return .ask(cloud)
    }

    /// The provider changed. A returned provider means: turn AI polish off and ask about it.
    public func providerToAskAfterSelecting(cloud: Provider?, enabled: Bool) -> Provider? {
        guard enabled, let cloud, !hasConsent(cloud) else { return nil }
        return cloud
    }

    /// A key was saved for `provider`. It is asked about only when that provider is the selected one.
    public func providerToAskAfterSavingKey(
        _ provider: Provider, isSaved: Bool, isSelected: Bool
    ) -> Provider? {
        guard isSaved, isSelected, !hasConsent(provider) else { return nil }
        return provider
    }

    /// The user allowed the provider: record it, select it, then turn AI polish on.
    public static func allow(
        _ provider: Provider, grant: (Provider) -> Void, select: (Provider) -> Void, enable: () -> Void
    ) {
        grant(provider)
        select(provider)
        enable()
    }

    /// The user refused: fall back to on-device processing, then turn AI polish on.
    public static func keepOnDevice(selectOnDevice: () -> Void, enable: () -> Void) {
        selectOnDevice()
        enable()
    }
}

public extension CloudPolishConsentFlow {
    /// Applies a move of the AI polish switch. A returned provider must be asked about first.
    @MainActor
    func apply(enabled: Bool, entitled: Bool, cloud: Provider?, setEnabled: (Bool) -> Void) -> Provider? {
        switch toggle(to: enabled, entitled: entitled, cloud: cloud) {
        case .ignore: return nil
        case .disable: setEnabled(false)
        case .enable: setEnabled(true)
        case let .ask(provider): return provider
        }
        return nil
    }

    /// Selects a provider. A returned one must be asked about, and AI polish is off until then.
    @MainActor
    func selecting(cloud: Provider?, enabled: Bool, select: () -> Void, disable: () -> Void) -> Provider? {
        select()
        guard let provider = providerToAskAfterSelecting(cloud: cloud, enabled: enabled) else { return nil }
        disable()
        return provider
    }
}

#if canImport(Combine)
public extension CloudPolishConsentFlow where Provider: RawRepresentable, Provider.RawValue == String {
    /// Saves a key. A returned provider must be asked about.
    @MainActor
    func saveKey(_ key: String, for provider: Provider, in settings: BYOKPolishSettings) -> Provider? {
        settings.save(key, for: provider)
        return providerToAskAfterSavingKey(
            provider,
            isSaved: settings.isSaved(provider),
            isSelected: settings.selectedProvider == provider.rawValue
        )
    }
}
#endif
