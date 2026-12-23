import Testing
@testable import RightKitPurchases

@Test func upgradeAndCompletionFollowOwnership() {
    var owner = TieredProOwnership(
        ownsMobileLifetime: false, ownsFullUpgrade: false, ownsFullLifetime: false,
        hasFullRights: false, serverLicenseKey: nil)
    #expect(!owner.isUpgrade)
    #expect(!owner.showsFullPanelWithPro)
    #expect(owner.fullProductID(upgrade: "u", direct: "d") == "d")
    #expect(owner.desktopLicenseKey(activated: "  ") == nil)
    #expect(owner.desktopLicenseKey(activated: " k ") == "k")
    owner.ownsMobileLifetime = true
    #expect(owner.isUpgrade)
    #expect(owner.showsFullPanelWithPro)
    #expect(owner.fullProductID(upgrade: "u", direct: "d") == "u")
    #expect(!owner.fullPurchaseComplete)
    owner.hasFullRights = true
    owner.serverLicenseKey = "server"
    #expect(!owner.isUpgrade)
    #expect(owner.fullPurchaseComplete)
    #expect(owner.desktopLicenseKey(activated: "other") == "server")
}
