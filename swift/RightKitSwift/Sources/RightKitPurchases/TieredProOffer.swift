/// What the full-tier purchase panel shows for one owner.
public struct TieredProOwnership: Equatable, Sendable {
    public var ownsMobileLifetime: Bool
    public var ownsFullUpgrade: Bool
    public var ownsFullLifetime: Bool
    public var hasFullRights: Bool
    public var serverLicenseKey: String?

    public init(
        ownsMobileLifetime: Bool, ownsFullUpgrade: Bool, ownsFullLifetime: Bool,
        hasFullRights: Bool, serverLicenseKey: String?
    ) {
        self.ownsMobileLifetime = ownsMobileLifetime
        self.ownsFullUpgrade = ownsFullUpgrade
        self.ownsFullLifetime = ownsFullLifetime
        self.hasFullRights = hasFullRights
        self.serverLicenseKey = serverLicenseKey
    }

    /// A mobile owner without full rights buys the upgrade, not the full product.
    public var isUpgrade: Bool { ownsMobileLifetime && !hasFullRights }
    public var fullPurchaseComplete: Bool { ownsFullUpgrade || ownsFullLifetime || hasFullRights }

    /// Whether a user who already has Pro still sees the full-tier panel.
    public var showsFullPanelWithPro: Bool {
        isUpgrade || ownsFullUpgrade || ownsFullLifetime || serverLicenseKey != nil
    }

    public func fullProductID(upgrade: String, direct: String) -> String { isUpgrade ? upgrade : direct }

    /// The key to copy to a desktop: the store's verified key, else the activated license's. Nil when blank.
    public func desktopLicenseKey(activated: String?) -> String? {
        guard let key = (serverLicenseKey ?? activated)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !key.isEmpty else { return nil }
        return key
    }
}

public extension TieredProStoreController {
    /// The full-tier product this owner is offered: the upgrade, else the full purchase.
    var offeredFullProductID: String {
        ownership.fullProductID(upgrade: productIDs.fullUpgrade, direct: productIDs.fullLifetime)
    }

    /// Nil until the store has loaded it.
    var offeredFullProduct: ProductInfo? {
        let id = offeredFullProductID
        return products.first { $0.id == id }
    }

    var ownership: TieredProOwnership {
        TieredProOwnership(
            ownsMobileLifetime: ownsMobileLifetime, ownsFullUpgrade: ownsFullUpgrade,
            ownsFullLifetime: ownsFullLifetime, hasFullRights: hasFullRights,
            serverLicenseKey: serverVerifiedFullLicenseKey)
    }
}
