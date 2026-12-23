import RightKitLicense

#if canImport(Combine)
/// Every change to what was bought or activated is followed by a fresh resolution.
public extension ProEntitlementResolver {
    func purchase(_ productID: String, from store: TieredProStoreController) async {
        await store.purchase(productID: productID)
        await resolve()
    }

    func purchase(choice: TieredProPurchaseChoice, from store: TieredProStoreController) async {
        await store.purchase(choice: choice)
        await resolve()
    }

    func restore(_ store: TieredProStoreController) async {
        await store.restore()
        await resolve()
    }

    func resolve(after change: @MainActor () async -> Void) async {
        await change()
        await resolve()
    }
}
#endif

public extension TieredProStoreController {
    /// Pro on screen: an activated license that verifies as Pro, or a store purchase.
    func entitles(licenseIsPro: Bool) -> Bool { licenseIsPro || hasPro }
}
