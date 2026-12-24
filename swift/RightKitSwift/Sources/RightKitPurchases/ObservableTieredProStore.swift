#if canImport(Observation) && canImport(Combine)
import Combine
import Observation
import RightKitLicense

/// ``TieredProStoreController`` for a screen built on Observation. The controller it holds does all
/// the purchase work and owns every rule; reading a fact here registers the view for its next change.
@MainActor
@Observable
public final class ObservableTieredProStore: ProStorefront {
    @ObservationIgnored private let controller: TieredProStoreController
    @ObservationIgnored private var observation: AnyCancellable?
    private var revision = 0

    public init(_ controller: TieredProStoreController) {
        self.controller = controller
        observation = controller.objectWillChange.sink { [weak self] _ in
            Task { @MainActor [weak self] in self?.changed() }
        }
    }

    private var current: TieredProStoreController {
        _ = revision
        return controller
    }

    private func changed() { revision &+= 1 }

    public var products: [ProductInfo] { current.products }
    public var activeProductID: String? { current.activeProductID }
    public var isBusy: Bool { current.isBusy }
    public var message: String { current.message }
    public var lastError: String? { current.lastError }
    public var productLoadState: ProductLoadState { current.productLoadState }
    public var deviceAuthorizationBlocked: Bool { current.deviceAuthorizationBlocked }
    public var hasActivePurchase: Bool { current.hasActivePurchase }
    public var hasPro: Bool { current.hasPro }
    public var ownsMobileLifetime: Bool { current.ownsMobileLifetime }
    public var ownsFullUpgrade: Bool { current.ownsFullUpgrade }
    public var ownsFullLifetime: Bool { current.ownsFullLifetime }
    public var hasFullRights: Bool { current.hasFullRights }
    public var purchaseChoices: [TieredProPurchaseChoice] { current.purchaseChoices }
    public func product(for choice: TieredProPurchaseChoice) -> ProductInfo? { current.product(for: choice) }

    public var storeKitAuthorizationProof: (signedTransaction: String, signedMobileTransaction: String?)? {
        current.storeKitAuthorizationProof
    }

    public func configure() async {
        await controller.configure()
        changed()
    }

    public func purchase(choice: TieredProPurchaseChoice) async {
        await controller.purchase(choice: choice)
        changed()
    }

    public func purchase(productID: String) async {
        await controller.purchase(productID: productID)
        changed()
    }

    public func restore() async {
        await controller.restore()
        changed()
    }

    public func retry() async {
        await controller.retry()
        changed()
    }

    public func refreshEntitlements() async {
        await controller.refreshEntitlements()
        changed()
    }

    public func recordServerVerifiedFullLicenseKey(_ key: String?) {
        controller.recordServerVerifiedFullLicenseKey(key)
        changed()
    }

    public func markDeviceAuthorizationGranted() {
        controller.markDeviceAuthorizationGranted()
        changed()
    }

    public func markDeviceAuthorizationDenied() {
        controller.markDeviceAuthorizationDenied()
        changed()
    }
}

extension ObservableTieredProStore {
    /// The store has named the product and no purchase or restore is under way.
    public func canPurchase(_ choice: TieredProPurchaseChoice) -> Bool { !isBusy && product(for: choice) != nil }
}
#endif
