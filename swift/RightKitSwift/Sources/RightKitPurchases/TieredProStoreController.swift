import Combine
import Foundation
import RightKitLicense

/// Product ids of a tiered lifetime Pro line-up: a mobile purchase, an upgrade on top of it that
/// inherits its account token, a full purchase, and an older full purchase still honoured.
public struct TieredProProductIDs: Equatable, Sendable {
    public let mobileLifetime: String
    public let fullUpgrade: String
    public let fullLifetime: String
    public let legacyLifetime: String

    public init(mobileLifetime: String, fullUpgrade: String, fullLifetime: String, legacyLifetime: String) {
        self.mobileLifetime = mobileLifetime
        self.fullUpgrade = fullUpgrade
        self.fullLifetime = fullLifetime
        self.legacyLifetime = legacyLifetime
    }

    public var all: [String] { [mobileLifetime, fullUpgrade, fullLifetime, legacyLifetime] }

    func purchaseConfig(storageNamespace: String, messages: PurchaseMessages) -> PurchaseConfig {
        PurchaseConfig(
            products: [
                ProductDefinition(id: mobileLifetime, entitlements: ["pro"], accountToken: .stored),
                ProductDefinition(id: fullUpgrade, accountToken: .inherited(from: mobileLifetime)),
                ProductDefinition(id: fullLifetime, entitlements: ["full"]),
                ProductDefinition(id: legacyLifetime, entitlements: ["full"]),
            ],
            accessPrecedence: [fullLifetime, legacyLifetime, mobileLifetime],
            proofRules: [
                ProofRule(primary: fullLifetime),
                ProofRule(primary: fullUpgrade, companion: mobileLifetime),
                ProofRule(primary: legacyLifetime),
                ProofRule(primary: mobileLifetime),
            ],
            storageNamespace: storageNamespace, messages: messages
        )
    }
}

public enum TieredProPurchaseChoice: String, CaseIterable, Identifiable, Sendable {
    case mobileLifetime
    case fullUpgrade
    case fullLifetime

    public var id: String { rawValue }
}

/// ``PurchaseController`` specialised for a ``TieredProProductIDs`` line-up, publishing the
/// ownership facts an app screen needs.
@MainActor
public final class TieredProStoreController: ObservableObject, ProPurchaseAuthorizing {
    @Published public private(set) var products: [ProductInfo] = []
    @Published public private(set) var activeProductID: String?
    @Published public private(set) var ownedProductIDs: Set<String> = []
    @Published public private(set) var isBusy = false
    @Published public var message = ""
    @Published public private(set) var productLoadState: ProductLoadState = .idle
    @Published public private(set) var lastError: String?
    @Published public private(set) var verifiedJWS: String?
    @Published public private(set) var originalTransactionID: String?
    @Published public private(set) var verifiedMobileJWS: String?
    @Published public private(set) var mobileAppAccountToken: UUID?
    @Published public private(set) var verifiedUpgradeJWS: String?
    @Published public private(set) var verifiedFullLifetimeJWS: String?
    @Published public private(set) var serverVerifiedFullLicenseKey: String?
    @Published public private(set) var deviceAuthorizationBlocked = false

    public let productIDs: TieredProProductIDs
    private let purchaseController: PurchaseController
    private var observation: AnyCancellable?
    private let blockedState: any LicenseDeviceStateStoring
    private let blockedKey: String
    private let hasPersistedAccess: () -> Bool
    private let saveAccess: (String) -> Void

    /// - Parameters:
    ///   - storageNamespace: prefix of the persisted purchase hints.
    ///   - blockedState: device-only storage for the original transaction the server refused.
    ///   - hasPersistedAccess: the app's offline access hint.
    ///   - saveAccess: records the active product id into that hint.
    public init(
        productIDs: TieredProProductIDs,
        storageNamespace: String,
        messages: PurchaseMessages = PurchaseMessages(),
        accountTokens: any AccountTokenStore,
        backend: any PurchaseBackend = StoreKit2Backend(),
        blockedState: any LicenseDeviceStateStoring,
        blockedKey: String,
        hasPersistedAccess: @escaping () -> Bool,
        saveAccess: @escaping (String) -> Void
    ) {
        self.productIDs = productIDs
        self.blockedState = blockedState
        self.blockedKey = blockedKey
        self.hasPersistedAccess = hasPersistedAccess
        self.saveAccess = saveAccess
        purchaseController = PurchaseController(
            config: productIDs.purchaseConfig(storageNamespace: storageNamespace, messages: messages),
            backend: backend,
            accountTokens: accountTokens
        )
        observation = purchaseController.objectWillChange.sink { [weak self] _ in
            Task { @MainActor [weak self] in self?.refreshPublishedState() }
        }
        refreshPublishedState()
    }

    public var hasActivePurchase: Bool { activeProductID != nil }
    public var hasPro: Bool { activeProductID != nil || hasPersistedAccess() }
    public var ownsMobileLifetime: Bool { ownedProductIDs.contains(productIDs.mobileLifetime) }
    public var ownsFullUpgrade: Bool { ownedProductIDs.contains(productIDs.fullUpgrade) }
    public var ownsFullLifetime: Bool { ownedProductIDs.contains(productIDs.fullLifetime) }
    public var ownsLegacyFullLifetime: Bool { ownedProductIDs.contains(productIDs.legacyLifetime) }
    public var hasMobileSource: Bool { ownsMobileLifetime || ownsLegacyFullLifetime }
    public var hasFullRights: Bool {
        ownsFullLifetime || ownsLegacyFullLifetime || serverVerifiedFullLicenseKey != nil
    }
    public var upgradeProofReady: Bool { ownsMobileLifetime && mobileAppAccountToken != nil }
    public var upgradeNeedsMobileProofSync: Bool { ownsMobileLifetime && mobileAppAccountToken == nil }

    public var mobileProduct: ProductInfo? { product(productIDs.mobileLifetime) }
    public var legacyProduct: ProductInfo? { product(productIDs.legacyLifetime) }
    public var fullUpgradeProduct: ProductInfo? { product(productIDs.fullUpgrade) }
    public var fullLifetimeProduct: ProductInfo? { product(productIDs.fullLifetime) }
    public var primaryProduct: ProductInfo? { products.first }

    public var purchaseChoices: [TieredProPurchaseChoice] {
        var choices: [TieredProPurchaseChoice] = []
        if !hasMobileSource { choices.append(.mobileLifetime) }
        if upgradeProofReady && !ownsFullUpgrade && !hasFullRights { choices.append(.fullUpgrade) }
        if !hasFullRights { choices.append(.fullLifetime) }
        return choices
    }

    public func productID(for choice: TieredProPurchaseChoice) -> String {
        switch choice {
        case .mobileLifetime: return productIDs.mobileLifetime
        case .fullUpgrade: return productIDs.fullUpgrade
        case .fullLifetime: return productIDs.fullLifetime
        }
    }

    public func configure() async {
        await purchaseController.configure()
        refreshPublishedState()
    }

    public func purchase() async { await purchase(choice: .mobileLifetime) }
    public func purchase(choice: TieredProPurchaseChoice) async { await purchase(productID: productID(for: choice)) }

    public func purchase(productID: String) async {
        isBusy = true
        await purchaseController.purchase(productID: productID)
        refreshPublishedState()
        isBusy = false
    }

    public func restore() async {
        isBusy = true
        await purchaseController.restore()
        refreshPublishedState()
        isBusy = false
    }

    public func retry() async {
        await purchaseController.retry()
        refreshPublishedState()
    }

    public func loadProducts() async {
        await purchaseController.loadProducts()
        refreshPublishedState()
    }

    public func refreshEntitlements() async {
        await purchaseController.refreshEntitlements()
        serverVerifiedFullLicenseKey = nil
        refreshPublishedState()
    }

    public var storeKitAuthorizationProof: (signedTransaction: String, signedMobileTransaction: String?)? {
        guard let proof = purchaseController.snapshot.proof else { return nil }
        return (proof.signedTransaction, proof.companionSignedTransaction)
    }

    private var ownsFullProof: Bool {
        ownsFullLifetime || (ownsFullUpgrade && ownsMobileLifetime) || ownsLegacyFullLifetime
    }

    public func recordServerVerifiedFullLicenseKey(_ key: String?) {
        guard let key, !key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, ownsFullProof else {
            serverVerifiedFullLicenseKey = nil
            return
        }
        serverVerifiedFullLicenseKey = key
    }

    public func markDeviceAuthorizationGranted() {
        purchaseController.markServerAccepted()
        deviceAuthorizationBlocked = false
        blockedState.set(nil, forKey: blockedKey)
        if let productID = activeProductID { saveAccess(productID) }
    }

    public func markDeviceAuthorizationDenied() {
        purchaseController.markServerRejected()
        deviceAuthorizationBlocked = true
        if let originalTransactionID {
            blockedState.set(Data(originalTransactionID.utf8), forKey: blockedKey)
        }
        if let productID = activeProductID { saveAccess(productID) }
    }

    private func product(_ id: String) -> ProductInfo? { products.first { $0.id == id } }

    private func refreshPublishedState() {
        products = purchaseController.products
        ownedProductIDs = purchaseController.snapshot.ownedProductIDs
        activeProductID = purchaseController.activeProductID
        originalTransactionID = purchaseController.snapshot.originalTransactionID
        verifiedMobileJWS = purchaseController.snapshot.signedTransaction(for: productIDs.mobileLifetime)
        verifiedUpgradeJWS = purchaseController.snapshot.signedTransaction(for: productIDs.fullUpgrade)
        verifiedFullLifetimeJWS = purchaseController.snapshot.signedTransaction(for: productIDs.fullLifetime)
        verifiedJWS = purchaseController.snapshot.signedTransaction(for: productIDs.legacyLifetime)
            ?? verifiedMobileJWS
        mobileAppAccountToken = purchaseController.snapshot.accountToken(for: productIDs.mobileLifetime)
        isBusy = purchaseController.isBusy
        message = purchaseController.message
        lastError = purchaseController.lastError
        productLoadState = purchaseController.loadState
        deviceAuthorizationBlocked = purchaseController.serverRejected
        if !ownsFullProof {
            serverVerifiedFullLicenseKey = nil
        }
    }
}
