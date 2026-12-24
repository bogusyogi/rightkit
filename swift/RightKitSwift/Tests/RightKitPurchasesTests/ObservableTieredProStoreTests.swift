import Foundation
import Testing
@testable import RightKitLicense
@testable import RightKitPurchases

private enum T {
    static let mobile = "t.mobile"
    static let upgrade = "t.upgrade"
    static let full = "t.full"
    static let blocked = "t.tiered.blockedOriginalTransactionID"
    static let ids = TieredProProductIDs(mobileLifetime: mobile, fullUpgrade: upgrade, fullLifetime: full)
}

private final class StoreDouble: PurchaseBackend, @unchecked Sendable {
    private let lock = NSLock()
    private var entitlements: [PurchaseTransaction] = []
    private var outcome: PurchaseOutcome = .cancelled
    private var continuation: AsyncStream<PurchaseTransaction>.Continuation?
    private(set) var finished: [UInt64] = []
    private(set) var sentTokens: [UUID?] = []
    private(set) var syncs = 0
    private lazy var stream = AsyncStream<PurchaseTransaction> { self.continuation = $0 }

    func setEntitlements(_ list: [PurchaseTransaction]) { lock.withLock { entitlements = list } }
    func setOutcome(_ next: PurchaseOutcome) { lock.withLock { outcome = next } }
    func deliver(_ transaction: PurchaseTransaction) { _ = stream; continuation?.yield(transaction) }

    func loadProducts(ids: [String]) async throws -> [ProductInfo] {
        ids.map { ProductInfo(id: $0, displayName: $0, displayPrice: "$1", description: "", kind: .nonConsumable) }
    }
    func purchase(productID: String, accountToken: UUID?) async throws -> PurchaseOutcome {
        lock.withLock { sentTokens.append(accountToken); return outcome }
    }
    func currentEntitlements() async -> [PurchaseTransaction] { lock.withLock { entitlements } }
    func updates() -> AsyncStream<PurchaseTransaction> { stream }
    func sync() async throws { lock.withLock { syncs += 1 } }
    func finish(_ transaction: PurchaseTransaction) async { lock.withLock { finished.append(transaction.id) } }
    func presentOfferCodeRedemption() async throws {}
    func requestRefund(for transaction: PurchaseTransaction) async throws -> RefundOutcome { .unsupported }
}

private func owned(_ id: UInt64, _ product: String, token: UUID? = nil, revoked: Bool = false) -> PurchaseTransaction {
    PurchaseTransaction(
        id: id, productID: product, revocationDate: revoked ? Date(timeIntervalSince1970: 1) : nil,
        appAccountToken: token, signedJWS: "jws-\(product)"
    )
}

@MainActor private func makeStore(
    _ backend: StoreDouble,
    hints: InMemoryStore = InMemoryStore(),
    fullOffers: TieredProFullOfferRule = .untilLifetimeOwned
) -> ObservableTieredProStore {
    ObservableTieredProStore(TieredProStoreController(
        productIDs: T.ids, storageNamespace: "t.tiered", accountTokens: InMemoryAccountTokenStore(),
        backend: backend, store: hints, fullOffers: fullOffers
    ))
}

@MainActor private func settle(_ condition: @MainActor () -> Bool) async {
    for _ in 0..<200 where !condition() { try? await Task.sleep(nanoseconds: 5_000_000) }
}

@Test func lineUpWithoutALegacyPurchaseNamesOnlyThreeProducts() {
    let config = T.ids.purchaseConfig(storageNamespace: "t.tiered", messages: PurchaseMessages())
    #expect(config.products.map(\.id) == [T.mobile, T.upgrade, T.full])
    #expect(config.accessPrecedence == [T.full, T.mobile])
    #expect(config.proofRules.map(\.primary) == [T.full, T.upgrade, T.mobile])
    #expect(config.proofRules.map(\.companion) == [nil, T.mobile, nil])
}

@Test @MainActor func onlyVerifiedPurchasesAreGrantedAndGrantedOnesFinished() async {
    let backend = StoreDouble()
    let store = makeStore(backend)
    await store.configure()
    for outcome in [PurchaseOutcome.unverified, .pending, .cancelled, .unknown] {
        backend.setOutcome(outcome)
        await store.purchase(choice: .mobileLifetime)
        #expect(!store.hasPro)
    }
    #expect(backend.finished.isEmpty)
    backend.setOutcome(.purchased(owned(7, T.mobile)))
    await store.purchase(choice: .mobileLifetime)
    #expect(store.hasPro)
    #expect(store.hasActivePurchase)
    #expect(!store.isBusy)
    #expect(backend.finished == [7])
    #expect(store.storeKitAuthorizationProof?.signedTransaction == "jws-\(T.mobile)")
}

@Test @MainActor func upgradeCarriesTheMobileTokenAndBothProofs() async {
    let backend = StoreDouble()
    let store = makeStore(backend)
    await store.configure()
    await store.purchase(productID: T.upgrade)
    #expect(backend.sentTokens.isEmpty)
    let token = UUID()
    backend.setEntitlements([owned(1, T.mobile, token: token)])
    await store.refreshEntitlements()
    #expect(store.purchaseChoices == [.fullUpgrade, .fullLifetime])
    backend.setOutcome(.purchased(owned(2, T.upgrade, token: token)))
    await store.purchase(choice: .fullUpgrade)
    #expect(backend.sentTokens == [token])
    #expect(store.storeKitAuthorizationProof?.signedTransaction == "jws-\(T.upgrade)")
    #expect(store.storeKitAuthorizationProof?.signedMobileTransaction == "jws-\(T.mobile)")
    #expect(store.purchaseChoices == [.fullLifetime])
}

@Test @MainActor func aServerLicenseKeyDoesNotHideTheLifetimeChoiceWhenOwnershipDecides() async {
    let backend = StoreDouble()
    backend.setEntitlements([owned(1, T.mobile, token: UUID()), owned(2, T.upgrade)])
    let byOwnership = makeStore(backend)
    let byRights = makeStore(backend, fullOffers: .untilFullRights)
    for store in [byOwnership, byRights] {
        await store.configure()
        store.recordServerVerifiedFullLicenseKey("key")
        #expect(store.hasFullRights)
        #expect(!store.ownsFullLifetime)
    }
    #expect(byOwnership.purchaseChoices == [.fullLifetime])
    #expect(byRights.purchaseChoices.isEmpty)
    backend.setEntitlements([owned(3, T.full)])
    await byOwnership.refreshEntitlements()
    #expect(byOwnership.ownsFullLifetime)
    #expect(byOwnership.purchaseChoices == [.mobileLifetime])
}

@Test @MainActor func restoreSyncsWithTheStoreBeforeReadingEntitlements() async {
    let backend = StoreDouble()
    let store = makeStore(backend)
    await store.configure()
    await store.restore()
    #expect(backend.syncs == 1)
    #expect(store.message == PurchaseMessages().nothingToRestore)
    backend.setEntitlements([owned(1, T.mobile)])
    await store.restore()
    #expect(store.hasPro)
    #expect(store.message == PurchaseMessages().restored)
}

@Test @MainActor func aDeliveredRevocationEndsAccessAndIsFinished() async {
    let backend = StoreDouble()
    backend.setEntitlements([owned(1, T.mobile)])
    let store = makeStore(backend)
    await store.configure()
    #expect(store.hasPro)
    backend.deliver(owned(1, T.mobile, revoked: true))
    await settle { !store.hasPro && !backend.finished.isEmpty }
    #expect(!store.hasPro)
    #expect(store.storeKitAuthorizationProof == nil)
    #expect(backend.finished == [1])
}

/// The app's own offline hint, as a host keeps it.
@MainActor private final class AccessHint {
    var productID: String?
    init(_ productID: String?) { self.productID = productID }
}

@MainActor private func makeController(_ backend: StoreDouble, _ hint: AccessHint) -> TieredProStoreController {
    TieredProStoreController(
        productIDs: T.ids, storageNamespace: "t.tiered", accountTokens: InMemoryAccountTokenStore(),
        backend: backend, store: InMemoryStore(),
        hasPersistedAccess: { MainActor.assumeIsolated { hint.productID != nil } },
        saveAccess: { id in MainActor.assumeIsolated { hint.productID = id } },
        clearAccess: { MainActor.assumeIsolated { hint.productID = nil } }
    )
}

@Test @MainActor func aRefundRemovesTheAppsOfflineAccess() async {
    let backend = StoreDouble()
    backend.setEntitlements([owned(1, T.mobile)])
    let hint = AccessHint(nil)
    let store = makeController(backend, hint)
    await store.configure()
    store.markDeviceAuthorizationGranted()
    #expect(hint.productID == T.mobile)
    backend.deliver(owned(1, T.mobile, revoked: true))
    await settle { !store.hasPro }
    #expect(hint.productID == nil)
    #expect(!store.hasPro)
}

@Test @MainActor func aRefundWhileTheAppWasClosedRemovesTheHintOnceTheStoreAnswers() async {
    let hint = AccessHint(T.mobile)
    let store = makeController(StoreDouble(), hint)
    #expect(store.hasPro) // no answer from the store yet: the owner keeps access
    await store.refreshEntitlements()
    #expect(hint.productID == nil)
    #expect(!store.hasPro)
}

@Test @MainActor func aDeliveredPurchaseGrantsAccessWithoutACall() async {
    let backend = StoreDouble()
    let store = makeStore(backend)
    await store.configure()
    backend.deliver(owned(9, T.full))
    await settle { store.ownsFullLifetime && !backend.finished.isEmpty }
    #expect(store.hasPro)
    #expect(backend.finished == [9])
}

@Test @MainActor func aServerRefusalIsRecordedButKeepsAccess() async {
    let backend = StoreDouble()
    backend.setEntitlements([owned(4, T.mobile)])
    let hints = InMemoryStore()
    let store = makeStore(backend, hints: hints)
    await store.configure()
    store.markDeviceAuthorizationDenied()
    #expect(store.deviceAuthorizationBlocked)
    #expect(store.hasPro)
    #expect(hints.string(forKey: T.blocked) == "4")
    store.markDeviceAuthorizationGranted()
    #expect(!store.deviceAuthorizationBlocked)
    #expect(hints.string(forKey: T.blocked) == nil)
}
