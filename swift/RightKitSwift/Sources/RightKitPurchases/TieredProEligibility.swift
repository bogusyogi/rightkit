/// Whether each tiered Pro purchase button may start a purchase.
public enum TieredProPurchaseEligibility {
    /// An upgrade additionally needs the proof of the mobile purchase it upgrades from.
    public static func canPurchaseFull(
        productAvailable: Bool, isBusy: Bool, alreadyComplete: Bool,
        isUpgrade: Bool, upgradeProofReady: Bool
    ) -> Bool {
        productAvailable && !isBusy && !alreadyComplete && (!isUpgrade || upgradeProofReady)
    }

    public static func canPurchaseMobile(productAvailable: Bool, isBusy: Bool, hasMobileSource: Bool) -> Bool {
        productAvailable && !isBusy && !hasMobileSource
    }
}
