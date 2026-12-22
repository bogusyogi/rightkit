import Testing
@testable import RightKitPurchases

@Test func tieredLineUpKeepsPrecedenceAndTokenInheritance() {
    let ids = TieredProProductIDs(mobileLifetime: "m", fullUpgrade: "u", fullLifetime: "f", legacyLifetime: "l")
    let config = ids.purchaseConfig(storageNamespace: "test.tiered", messages: PurchaseMessages())
    #expect(config.accessPrecedence == ["f", "l", "m"])
    #expect(config.proofRules.map(\.primary) == ["f", "u", "l", "m"])
    #expect(config.products.map(\.id) == ids.all)
}
