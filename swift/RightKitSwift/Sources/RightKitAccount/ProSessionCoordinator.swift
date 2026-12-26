#if canImport(Observation) && canImport(Combine) && canImport(AuthenticationServices)
import AuthenticationServices
import Foundation
import Observation
import RightKitCredentials
import RightKitLicense

/// Where an app already keeps its license token and device id.
public struct ProSessionStorageNames: Sendable {
    public var tokenService: String
    public var tokenAccount: String
    public var deviceIDAccount: String

    public init(tokenService: String, tokenAccount: String, deviceIDAccount: String) {
        self.tokenService = tokenService
        self.tokenAccount = tokenAccount
        self.deviceIDAccount = deviceIDAccount
    }

    /// The device id kept under these names, created on first use; empty when the Keychain fails.
    public func deviceID() -> String {
        (try? KeychainLicenseStore(service: tokenService).requireDeviceID(account: deviceIDAccount)) ?? ""
    }
}

/// The account screen's sentences; the app supplies every one.
public struct ProSessionCopy: Sendable {
    public var appleCredentialUnusable: String
    public var appleSignInNotFinished: @Sendable (String) -> String
    public var signedInWithApple: String
    public var appleSignInFailed: @Sendable (String) -> String
    public var signedOut: String
    public var accountDeleted: String
    public var accountNotDeleted: @Sendable (String) -> String
    public var purchaseLinked: String
    public var purchaseNotLinked: @Sendable (String) -> String
    public var activateFirst: String

    public init(
        appleCredentialUnusable: String,
        appleSignInNotFinished: @escaping @Sendable (String) -> String,
        signedInWithApple: String,
        appleSignInFailed: @escaping @Sendable (String) -> String,
        signedOut: String,
        accountDeleted: String,
        accountNotDeleted: @escaping @Sendable (String) -> String,
        purchaseLinked: String,
        purchaseNotLinked: @escaping @Sendable (String) -> String,
        activateFirst: String
    ) {
        self.appleCredentialUnusable = appleCredentialUnusable
        self.appleSignInNotFinished = appleSignInNotFinished
        self.signedInWithApple = signedInWithApple
        self.appleSignInFailed = appleSignInFailed
        self.signedOut = signedOut
        self.accountDeleted = accountDeleted
        self.accountNotDeleted = accountNotDeleted
        self.purchaseLinked = purchaseLinked
        self.purchaseNotLinked = purchaseNotLinked
        self.activateFirst = activateFirst
    }
}

/// Pro on this device from three sources (signed license token, device lease, store purchase),
/// with the optional account that links them.
@MainActor
@Observable
public final class ProSessionCoordinator<Store: ProStorefront>: ProLicenseSource {
    public var claims: LicenseClaims?
    public private(set) var leaseClaims: LicenseClaims?
    public private(set) var proState: ProEntitlementResolver.ProResolutionState = .resolving
    public let storeKit: Store
    public let account: AccountSessionModel
    public var accountMessage = ""
    public private(set) var isAccountBusy = false
    public private(set) var windowsLinkCode: WindowsLinkCode?

    public var isPro: Bool {
        claims?.isPro == true || leaseClaims?.isPro == true || storeKit.hasPro
    }

    @ObservationIgnored private let appID: String
    @ObservationIgnored private let names: ProSessionStorageNames
    @ObservationIgnored private let copy: ProSessionCopy
    @ObservationIgnored private let deviceIdUnavailable: any Error
    @ObservationIgnored private let leaseStore: any LicenseStore
    @ObservationIgnored private let publicKeyBase64url: String
    @ObservationIgnored private let deviceIdProvider: () -> String
    @ObservationIgnored private let bridgeGate: BridgeConsumptionGate
    @ObservationIgnored private let bridgeTokens: any ProBridgeTokenStoring
    @ObservationIgnored private let bridge: ContinuityBridgeClient
    @ObservationIgnored private let links: DeviceProLinkClient
    @ObservationIgnored private let resolutionMessages: ProResolutionMessages
    @ObservationIgnored private let onBridgePublishFailure: (Error) -> Void
    @ObservationIgnored private var leaseRecord: StoredLicense?
    @ObservationIgnored private var resolver: ProEntitlementResolver?
    @ObservationIgnored private var didConfigureStore = false

    public init(
        appID: String,
        names: ProSessionStorageNames,
        copy: ProSessionCopy,
        deviceIdUnavailable: any Error,
        storeKit: Store,
        leaseStore: any LicenseStore,
        publicKeyBase64url: String = RightSuiteAPI.licensePublicKeyBase64url,
        deviceId: @escaping () -> String,
        bridgeGate: BridgeConsumptionGate,
        bridgeTokens: any ProBridgeTokenStoring,
        bridge: ContinuityBridgeClient,
        account: AccountSessionModel,
        links: DeviceProLinkClient,
        resolutionMessages: ProResolutionMessages,
        onBridgePublishFailure: @escaping (Error) -> Void = { _ in }
    ) {
        self.appID = appID
        self.names = names
        self.copy = copy
        self.deviceIdUnavailable = deviceIdUnavailable
        self.storeKit = storeKit
        self.leaseStore = leaseStore
        self.publicKeyBase64url = publicKeyBase64url
        self.deviceIdProvider = deviceId
        self.bridgeGate = bridgeGate
        self.bridgeTokens = bridgeTokens
        self.bridge = bridge
        self.account = account
        self.links = links
        self.resolutionMessages = resolutionMessages
        self.onBridgePublishFailure = onBridgePublishFailure
    }

    /// There is a signed-in account and an App Store purchase to link to it.
    public var canLinkPurchase: Bool { account.status.signedIn && storeKit.hasPro }

    public func load() {
        guard let token = loadToken() else {
            claims = nil
            return
        }
        claims = verify(token: token)
    }

    public func setToken(_ token: String) {
        let trimmed = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        try? tokenItems().setString(names.tokenAccount, trimmed)
        claims = verify(token: trimmed)
        if claims != nil { bridgeGate.allow() }
    }

    /// Changes nothing when the token could not be deleted: Pro would be back at the next launch.
    public func clear() {
        guard (try? tokenItems().delete(names.tokenAccount)) != nil else { return }
        claims = nil
        removeLease()
    }

    public func resolvePro() async {
        if !didConfigureStore {
            didConfigureStore = true
            await storeKit.configure()
        } else {
            await storeKit.refreshEntitlements()
        }
        let resolver = self.resolver ?? ProEntitlementResolver(
            source: self, purchase: storeKit, bridge: bridge, tokens: bridgeTokens,
            messages: resolutionMessages, onBridgePublishFailure: onBridgePublishFailure
        )
        self.resolver = resolver
        await resolver.resolve()
        proState = resolver.state
    }

    /// Runs a purchase on the store, then links it and resolves again.
    public func purchase(_ buy: @MainActor (Store) async -> Void) async {
        await buy(storeKit)
        await linkPurchaseIfSignedIn()
        await resolvePro()
    }

    public func restorePurchases() async {
        await purchase { await $0.restore() }
    }

    /// `credential` is nil when the authorization holds no Apple ID credential: an unusable credential, not an
    /// answer from the server.
    public func signInWithApple(_ credential: AppleIdentityCredential?) async {
        guard !isAccountBusy else { return }
        isAccountBusy = true
        defer { isAccountBusy = false }
        accountMessage = ""
        guard let identityToken = credential?.tokenString else {
            accountMessage = copy.appleCredentialUnusable
            return
        }
        do {
            try await account.signInWithApple(identityToken: identityToken)
        } catch {
            accountMessage = copy.appleSignInNotFinished(error.localizedDescription)
            return
        }
        accountMessage = copy.signedInWithApple
        await linkPurchaseIfSignedIn()
        await resolvePro()
    }

    public func reportAppleSignInFailure(_ error: Error) {
        if (error as? ASAuthorizationError)?.code == .canceled { return }
        accountMessage = copy.appleSignInFailed(error.localizedDescription)
    }

    public func signOutAccount() async {
        guard !isAccountBusy else { return }
        isAccountBusy = true
        defer { isAccountBusy = false }
        windowsLinkCode = nil
        await account.signOut()
        accountMessage = copy.signedOut
    }

    public func deleteAccount() async {
        guard !isAccountBusy else { return }
        isAccountBusy = true
        defer { isAccountBusy = false }
        do {
            try await account.delete()
            windowsLinkCode = nil
            accountMessage = copy.accountDeleted
        } catch {
            accountMessage = copy.accountNotDeleted(error.localizedDescription)
        }
    }

    public func linkPurchaseToAccount() async throws {
        _ = try account.bearerToken()
        guard storeKit.hasPro, let proof = storeKit.storeKitAuthorizationProof else {
            throw AccountSessionError.noPurchaseToLink
        }
        let boundDeviceId = try requireDeviceId()
        let linked = try await account.linkStoreKit(
            signedTransaction: proof.signedTransaction, deviceId: boundDeviceId
        )
        try await persistLeasedLicense(linked.lease, activationToken: linked.activationToken)
    }

    /// Links a store purchase when an account is signed in, and publishes the outcome in ``accountMessage``.
    public func linkPurchaseIfSignedIn() async {
        guard account.status.signedIn, storeKit.hasPro else { return }
        do {
            try await linkPurchaseToAccount()
            accountMessage = copy.purchaseLinked
        } catch {
            accountMessage = copy.purchaseNotLinked(error.localizedDescription)
        }
    }

    public func requestWindowsLinkCode() async {
        guard !isAccountBusy else { return }
        guard let record = leaseRecord, let token = record.activationToken, let leaseId = record.leaseId,
              !token.isEmpty, !leaseId.isEmpty, isLocallyPro || storeKit.hasPro
        else {
            accountMessage = copy.activateFirst
            return
        }
        isAccountBusy = true
        defer { isAccountBusy = false }
        accountMessage = ""
        do {
            windowsLinkCode = try await links.requestWindowsLinkCode(
                activationToken: token, leaseId: leaseId, deviceId: record.deviceId
            )
        } catch {
            windowsLinkCode = nil
            accountMessage = error.localizedDescription
        }
    }

    private func removeLease() {
        bridgeGate.suppress()
        let released = leaseRecord
        let release = released?.leaseId.flatMap { leaseId -> URLRequest? in
            guard !leaseId.isEmpty, !deviceId.isEmpty else { return nil }
            return links.leaseRemovalRequest(leaseId: leaseId, deviceId: deviceId)
        }
        leaseClaims = nil
        leaseRecord = nil
        let store = leaseStore
        let session = links.transport
        Task {
            if let release { _ = try? await session.send(release) }
            try? await store.remove()
        }
    }

    func verify(token: String) -> LicenseClaims? {
        let deviceId = deviceId
        guard !publicKeyBase64url.isEmpty, !deviceId.isEmpty else { return nil }
        do {
            let verifier = try LicenseVerifier(publicKeyBase64url: publicKeyBase64url)
            let now = Int(Date().timeIntervalSince1970)
            return try verifier.verify(token: token, app: appID, deviceId: deviceId, now: now)
        } catch {
            return nil
        }
    }

    public var deviceId: String { deviceIdProvider() }

    public var isLocallyPro: Bool { claims?.isPro == true || leaseClaims?.isPro == true }

    public var activationToken: String? { leaseRecord?.activationToken }

    public var isBridgeConsumptionSuppressed: Bool { bridgeGate.isSuppressed }

    public func reloadLocalLicense() async {
        let record = await leaseStore.load()
        leaseRecord = record
        leaseClaims = verifiedLeaseClaims(record)
    }

    public func persistLeasedLicense(_ lease: LicenseLeaseEnvelope, activationToken: String) async throws {
        let stored = try LicenseActivationClient.license(
            fromLease: lease, activationToken: activationToken, deviceId: try requireDeviceId(),
            publicKeyBase64url: publicKeyBase64url
        )
        try await leaseStore.save(stored)
        leaseRecord = stored
        leaseClaims = verifiedLeaseClaims(stored)
    }

    private func verifiedLeaseClaims(_ record: StoredLicense?) -> LicenseClaims? {
        let deviceId = deviceId
        guard !publicKeyBase64url.isEmpty, !deviceId.isEmpty else { return nil }
        return record?.authorizedClaims(publicKeyBase64url: publicKeyBase64url, app: appID, deviceId: deviceId)
    }

    private func tokenItems() throws -> SecretsStore {
        try SecretsStore(namespace: names.tokenService, environment: [:])
    }

    private func loadToken() -> String? {
        try? tokenItems().getString(names.tokenAccount)
    }

    private func requireDeviceId() throws -> String {
        let id = deviceId
        guard !id.isEmpty else { throw deviceIdUnavailable }
        return id
    }
}
#endif
