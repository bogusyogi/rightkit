import Foundation

public enum CachedProAccessSource: String, Codable, Equatable, Sendable {
    case none
    case storeKit
}

public struct CachedProAccessSnapshot: Codable, Equatable {
    public var isActive: Bool
    public var source: CachedProAccessSource
    public var productID: String?
    public var verifiedAt: Date?

    public init(isActive: Bool, source: CachedProAccessSource, productID: String?, verifiedAt: Date?) {
        self.isActive = isActive
        self.source = source
        self.productID = productID
        self.verifiedAt = verifiedAt
    }
}

/// The host's defaults keys for the cached entitlement.
public struct CachedProAccessKeys: Sendable {
    public let active: String
    public let source: String
    public let productID: String
    public let verifiedAt: String

    public init(active: String, source: String, productID: String, verifiedAt: String) {
        self.active = active
        self.source = source
        self.productID = productID
        self.verifiedAt = verifiedAt
    }
}

/// The last verified store entitlement. Access is granted only by a stored `true`: a missing or
/// unreadable value reads as not entitled.
public struct CachedProAccessStore {
    private let keys: CachedProAccessKeys
    private let defaults: UserDefaults

    public init(keys: CachedProAccessKeys, defaults: UserDefaults = .standard) {
        self.keys = keys
        self.defaults = defaults
    }

    public var snapshot: CachedProAccessSnapshot {
        CachedProAccessSnapshot(
            isActive: defaults.bool(forKey: keys.active),
            source: CachedProAccessSource(rawValue: defaults.string(forKey: keys.source) ?? "") ?? .none,
            productID: defaults.string(forKey: keys.productID),
            verifiedAt: defaults.object(forKey: keys.verifiedAt) as? Date
        )
    }

    public var isActive: Bool { snapshot.isActive }

    /// Pro where no store is running: an activated license that verifies as Pro, or a saved purchase.
    public func entitles(licenseIsPro: Bool) -> Bool { licenseIsPro || isActive }

    public func saveStoreKitEntitlement(productID: String, verifiedAt: Date = Date()) {
        defaults.set(true, forKey: keys.active)
        defaults.set(CachedProAccessSource.storeKit.rawValue, forKey: keys.source)
        defaults.set(productID, forKey: keys.productID)
        defaults.set(verifiedAt, forKey: keys.verifiedAt)
    }

    /// Removes only an entitlement the store granted.
    public func clearStoreKitEntitlement() {
        if snapshot.source == .storeKit {
            defaults.set(false, forKey: keys.active)
            defaults.set(CachedProAccessSource.none.rawValue, forKey: keys.source)
            defaults.removeObject(forKey: keys.productID)
            defaults.removeObject(forKey: keys.verifiedAt)
        }
    }
}
