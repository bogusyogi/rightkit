import Foundation

/// Typed access to the key store for hosts that model providers as string enums.
public extension BYOKPolishKeyStore {
    /// The saved choice among every case of `P`, or `fallback`.
    func selectedProvider<P: RawRepresentable & CaseIterable>(fallback: P) -> P where P.RawValue == String {
        P(rawValue: selectedProvider(validProviderIDs: P.allCases.map(\.rawValue))) ?? fallback
    }

    func saveSelectedProvider<P: RawRepresentable>(_ provider: P) where P.RawValue == String {
        saveSelectedProvider(provider.rawValue)
    }

    /// One value per case of `P` that has a non-empty key, in case order.
    func credentials<P: RawRepresentable & CaseIterable, C>(
        for providers: P.Type, make: (P, String) -> C
    ) -> [C] where P.RawValue == String {
        providers.allCases.compactMap { provider in
            guard let key = key(for: provider.rawValue), !key.isEmpty else { return nil }
            return make(provider, key)
        }
    }
}

#if canImport(Combine)
public extension BYOKPolishSettings {
    func isSaved<P: RawRepresentable>(_ provider: P) -> Bool where P.RawValue == String {
        savedProviders.contains(provider.rawValue)
    }

    func save<P: RawRepresentable>(_ key: String, for provider: P) where P.RawValue == String {
        save(key, for: provider.rawValue)
    }

    func clear<P: RawRepresentable>(_ provider: P) where P.RawValue == String {
        clear(provider.rawValue)
    }

    func select<P: RawRepresentable>(_ provider: P) where P.RawValue == String {
        select(provider.rawValue)
    }
}
#endif
