import Foundation
import Testing
@testable import RightKitLicense

// The HeardRight iOS licence move: resolver precedence without a server, the persisted bridge flag,
// adoption of removals kept in device state, and a removal whose local delete fails.

@MainActor
private final class FakePurchase: ProPurchaseAuthorizing {
    var hasActivePurchase = false
    var hasPro = false
    var storeKitAuthorizationProof: (signedTransaction: String, signedMobileTransaction: String?)? { nil }
    func recordServerVerifiedFullLicenseKey(_ key: String?) {}
    func markDeviceAuthorizationGranted() {}
    func markDeviceAuthorizationDenied() {}
}

private struct DeleteRefused: Error {}

private struct UndeletableStore: LicenseStore {
    let record: StoredLicense
    func load() async -> StoredLicense? { record }
    func save(_ license: StoredLicense) async throws {}
    func remove() async throws { throw DeleteRefused() }
}

private func configuration() -> LicenseClientConfiguration {
    LicenseClientConfiguration(app: "testapp", baseURL: URL(string: "https://license.invalid/v1/licenses")!, deviceID: { "device-1" })
}

@MainActor
private func resolver(_ record: StoredLicense?, purchase: FakePurchase, sync: Bool) async -> ProEntitlementResolver {
    let license = LicenseController(client: LicenseActivationClient(configuration: configuration(), store: InMemoryLicenseStore(record)))
    await license.waitForPendingOperations()
    return ProEntitlementResolver(
        license: license, purchase: purchase, bridge: ContinuityBridgeClient(configuration: configuration()),
        publicKeyBase64url: "", isSyncEnabled: { sync }, readBridgeToken: { nil }, writeBridgeToken: { _ in }
    )
}

@Test @MainActor func unverifiedRecordsNeverResolveToPro() async {
    let tokenless = await resolver(StoredLicense(status: "active", deviceId: "device-1"), purchase: FakePurchase(), sync: false)
    await tokenless.resolve()
    #expect(tokenless.state == .needsReconnect)

    let unsigned = await resolver(StoredLicense(status: "active", deviceId: "device-1", activationToken: "t"), purchase: FakePurchase(), sync: false)
    await unsigned.resolve()
    #expect(unsigned.state == .free(nil))

    let synced = await resolver(nil, purchase: FakePurchase(), sync: true)
    await synced.resolve()
    #expect(synced.state == .free(.noBridgeAvailable))
}

@Test @MainActor func unreachableStorePurchaseKeepsProOnlyWhileTheStoreSaysSo() async {
    let purchase = FakePurchase()
    purchase.hasActivePurchase = true
    purchase.hasPro = true
    let kept = await resolver(nil, purchase: purchase, sync: false)
    await kept.resolve()
    #expect(kept.state == .pro(source: .storeKit))

    purchase.hasPro = false
    let dropped = await resolver(nil, purchase: purchase, sync: false)
    await dropped.resolve()
    #expect(dropped.state == .free(.unreachable("No verified App Store transaction is available yet.")))
}

@Test @MainActor func aRefundSeenOnReturnToTheFrontEndsProInTheSamePass() async {
    let purchase = FakePurchase()
    purchase.hasActivePurchase = true
    purchase.hasPro = true
    let pro = await resolver(nil, purchase: purchase, sync: false)
    await pro.resolve()
    #expect(pro.isPro)

    let license = LicenseController(client: LicenseActivationClient(configuration: configuration(), store: InMemoryLicenseStore(nil)))
    await pro.resolveOnForeground(license: license) {
        purchase.hasActivePurchase = false
        purchase.hasPro = false
    }
    #expect(!pro.isPro)
}

@Test func flagStateKeepsTheBooleanUnderItsOwnKey() {
    let suite = NSTemporaryDirectory() + "test.flag.\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    defaults.set(true, forKey: "app.flag")
    let gate = BridgeConsumptionGate(storage: UserDefaultsFlagLicenseDeviceState(flagKey: "app.flag", defaults: defaults), namespace: "testapp")
    #expect(gate.isSuppressed)
    gate.allow()
    #expect(defaults.object(forKey: "app.flag") == nil)
    gate.suppress()
    #expect(defaults.bool(forKey: "app.flag"))
}

@Test func removalsKeptInDeviceStateAreAdoptedThenDeleted() async {
    let legacy = InMemoryLicenseDeviceState()
    legacy.set(Data("token-1".utf8), forKey: "old.token")
    legacy.set(Data(#"[{"deviceIdHash":"h","leaseId":"l"}]"#.utf8), forKey: "old.leases")
    let queue = PendingLicenseRemovalQueue(storage: InMemoryLicenseDeviceState(), namespace: "testapp")
    let added = await LegacyLicenseRemovalMigration.adopt(into: queue, from: legacy, activationTokenKey: "old.token", leaseRemovalsKey: "old.leases")
    #expect(added == 2)
    #expect(legacy.data(forKey: "old.token") == nil)
    #expect(legacy.data(forKey: "old.leases") == nil)
}

@Test @MainActor func failedLocalDeleteKeepsTheLicenseAndQueuesNothing() async {
    var messages = LicenseMessages()
    messages.removeFailedPrefix = "Not removed: "
    let record = StoredLicense(status: "active", deviceId: "device-1", activationToken: "t")
    let state = InMemoryLicenseDeviceState()
    let license = LicenseController(
        client: LicenseActivationClient(configuration: configuration(), store: UndeletableStore(record: record)),
        deviceState: state, messages: messages
    )
    await license.remove()
    #expect(license.license == record)
    #expect(license.message.hasPrefix("Not removed: "))
    #expect(!license.isBridgeConsumptionSuppressed)
    let owed = await license.retryPendingRemovals()
    #expect(owed.isEmpty)
}

@Test @MainActor func aLicenseThatCouldNotBeDeletedIsNotCalledRemoved() async {
    let record = StoredLicense(status: "active", deviceId: "device-1")
    let client = LicenseActivationClient(configuration: configuration(), store: UndeletableStore(record: record))
    for license in [
        LicenseController(client: client),
        LicenseController(client: client, deviceState: InMemoryLicenseDeviceState(), messages: LicenseMessages()),
    ] {
        await license.remove()
        #expect(license.license == record)
        #expect(license.message == DeleteRefused().localizedDescription)
    }
}
