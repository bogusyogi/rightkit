import Foundation
#if canImport(Combine)
import Combine

/// A store the app drives from its own screen: ``ProPurchaseAuthorizing`` plus the calls that
/// reload it.
@MainActor
public protocol ProStorefront: ProPurchaseAuthorizing {
    func configure() async
    func refreshEntitlements() async
    func restore() async
}

/// The App Store half of ``ProEntitlementResolver``. RightKitPurchases' `TieredProStoreController`
/// conforms.
@MainActor
public protocol ProPurchaseAuthorizing: AnyObject {
    /// A verified (or not yet re-verified cached) store purchase is present.
    var hasActivePurchase: Bool { get }
    /// Pro from the store, including the persisted offline hint.
    var hasPro: Bool { get }
    var storeKitAuthorizationProof: (signedTransaction: String, signedMobileTransaction: String?)? { get }
    func recordServerVerifiedFullLicenseKey(_ key: String?)
    func markDeviceAuthorizationGranted()
    func markDeviceAuthorizationDenied()
}

/// The device-license half of ``ProEntitlementResolver``, for an app that keeps its own license
/// records. An app using ``LicenseController`` does not implement this.
@MainActor
public protocol ProLicenseSource: AnyObject {
    var deviceId: String { get }
    var isLocallyPro: Bool { get }
    var activationToken: String? { get }
    var isBridgeConsumptionSuppressed: Bool { get }
    var needsReconnect: Bool { get }
    func reloadLocalLicense() async
    func persistLeasedLicense(_ lease: LicenseLeaseEnvelope, activationToken: String) async throws
}

public extension ProLicenseSource {
    var needsReconnect: Bool { false }
    func reloadLocalLicense() async {}
}

/// Where a continuity bridge token is kept between devices.
public protocol ProBridgeTokenStoring: Sendable {
    var isSyncEnabled: Bool { get }
    func read() -> String?
    func write(_ token: String) throws
    func delete() throws
}

/// What an exchanged bridge lease resolves to when it cannot be used.
public struct ProResolutionMessages: Sendable {
    public var leaseNotSaved: String
    /// Non-nil: after saving an exchanged lease the source must report Pro, or this is the failure.
    public var leaseNotPro: String?

    public init(leaseNotSaved: String = "Could not save the device entitlement locally.", leaseNotPro: String? = nil) {
        self.leaseNotSaved = leaseNotSaved
        self.leaseNotPro = leaseNotPro
    }
}

@MainActor
private final class LicenseControllerSource: ProLicenseSource {
    private let license: LicenseController
    private let publicKeyBase64url: String
    private let requiresAllowedScope: Bool

    init(license: LicenseController, publicKeyBase64url: String, requiresAllowedScope: Bool) {
        self.license = license
        self.publicKeyBase64url = publicKeyBase64url
        self.requiresAllowedScope = requiresAllowedScope
    }

    var deviceId: String { license.client.configuration.deviceID() }
    var isLocallyPro: Bool { requiresAllowedScope ? license.isProWithinAllowedScopes : license.isProCandidate }
    var activationToken: String? { license.license?.activationToken }
    var isBridgeConsumptionSuppressed: Bool { license.isBridgeConsumptionSuppressed }
    var needsReconnect: Bool { requiresAllowedScope ? license.needsReconnectWithinAllowedScopes : license.needsReconnect }

    func persistLeasedLicense(_ lease: LicenseLeaseEnvelope, activationToken: String) async throws {
        let stored = try LicenseActivationClient.license(
            fromLease: lease, activationToken: activationToken, deviceId: deviceId,
            publicKeyBase64url: publicKeyBase64url
        )
        try await license.persist(stored)
    }
}

/// Decides where Pro comes from, in order: a store purchase (authorized with the server, kept when
/// the server is unreachable or refuses), then the signed device license, then a continuity bridge
/// from another device (only with sync on). Anything unverified resolves to not Pro.
@MainActor
public final class ProEntitlementResolver: ObservableObject {
    public enum ProSource: Equatable, Sendable {
        case storeKit
        case license
    }

    public enum ProResolutionState: Equatable, Sendable {
        case resolving
        case pro(source: ProSource)
        case free(ContinuityBridgeFailure?)
        case needsReconnect
    }

    @Published public private(set) var state: ProResolutionState = .resolving

    public var isPro: Bool {
        if case .pro = state { return true }
        return false
    }

    private let license: any ProLicenseSource
    private let messages: ProResolutionMessages
    private let purchase: any ProPurchaseAuthorizing
    private let bridge: ContinuityBridgeClient
    private let isSyncEnabled: () -> Bool
    private let readBridgeToken: () -> String?
    private let writeBridgeToken: (String) throws -> Void
    private let onBridgePublishFailure: (Error) -> Void
    private let storeKitPublishesBridge: Bool

    private var isResolving = false

    public init(
        license: LicenseController,
        purchase: any ProPurchaseAuthorizing,
        bridge: ContinuityBridgeClient,
        publicKeyBase64url: String,
        isSyncEnabled: @escaping () -> Bool,
        readBridgeToken: @escaping () -> String?,
        writeBridgeToken: @escaping (String) throws -> Void,
        onBridgePublishFailure: @escaping (Error) -> Void = { _ in },
        storeKitPublishesBridge: Bool = false,
        requiresAllowedScope: Bool = false
    ) {
        self.license = LicenseControllerSource(
            license: license, publicKeyBase64url: publicKeyBase64url, requiresAllowedScope: requiresAllowedScope
        )
        self.messages = ProResolutionMessages()
        self.purchase = purchase
        self.bridge = bridge
        self.isSyncEnabled = isSyncEnabled
        self.readBridgeToken = readBridgeToken
        self.writeBridgeToken = writeBridgeToken
        self.onBridgePublishFailure = onBridgePublishFailure
        self.storeKitPublishesBridge = storeKitPublishesBridge
    }

    public init(
        source: any ProLicenseSource,
        purchase: any ProPurchaseAuthorizing,
        bridge: ContinuityBridgeClient,
        tokens: any ProBridgeTokenStoring,
        messages: ProResolutionMessages = ProResolutionMessages(),
        onBridgePublishFailure: @escaping (Error) -> Void = { _ in }
    ) {
        self.license = source
        self.messages = messages
        self.purchase = purchase
        self.bridge = bridge
        self.isSyncEnabled = { tokens.isSyncEnabled }
        self.readBridgeToken = { tokens.read() }
        self.writeBridgeToken = { try tokens.write($0) }
        self.onBridgePublishFailure = onBridgePublishFailure
        self.storeKitPublishesBridge = false
    }

    /// The pass of an app that comes to the front: queued licence removals are delivered, then
    /// `reloadStore` reads the store again, then the resolve. The store comes before the resolve so that
    /// a refund made while the app was in the background is seen.
    public func resolveOnForeground(license: LicenseController, reloadStore: @MainActor () async -> Void) async {
        await license.retryPendingRemovals()
        await reloadStore()
        await resolve()
    }

    public func resolve() async {
        guard !isResolving else { return }
        isResolving = true
        defer { isResolving = false }

        await license.reloadLocalLicense()

        let storeKitPurchasePresent = purchase.hasActivePurchase
        let licenseLocallyPro = license.isLocallyPro
        var storeKitFailure: ContinuityBridgeFailure?

        if storeKitPurchasePresent {
            switch await authorizeStoreKitDevice() {
            case .authorized:
                purchase.markDeviceAuthorizationGranted()
                state = .pro(source: .storeKit)
                return
            case let .terminal(failure):
                purchase.markDeviceAuthorizationDenied()
                storeKitFailure = failure
                state = .pro(source: .storeKit)
                return
            case let .unreachable(failure):
                storeKitFailure = failure
                if purchase.hasPro {
                    state = .pro(source: .storeKit)
                    return
                }
            }
        }

        if licenseLocallyPro {
            if isSyncEnabled() {
                await publishLicenseBridge()
            }
            state = .pro(source: .license)
            return
        }

        guard isSyncEnabled() else {
            state = resolvedFreeState(bridgeFailure: storeKitFailure)
            return
        }
        guard !license.isBridgeConsumptionSuppressed else {
            state = resolvedFreeState(bridgeFailure: storeKitFailure)
            return
        }
        guard let bridgeToken = readBridgeToken() else {
            state = resolvedFreeState(bridgeFailure: storeKitFailure ?? .noBridgeAvailable)
            return
        }
        let deviceId = license.deviceId
        guard !deviceId.isEmpty else {
            state = resolvedFreeState(bridgeFailure: .unreachable("No local device id."))
            return
        }

        do {
            let exchanged = try await bridge.exchange(bridgeToken: bridgeToken, deviceId: deviceId)
            guard exchanged.ok != false,
                  let activationToken = exchanged.activationToken,
                  let lease = exchanged.lease else {
                state = resolvedFreeState(
                    bridgeFailure: .rejected(exchanged.message ?? "The bridge exchange returned no device lease.")
                )
                return
            }
            do {
                try await license.persistLeasedLicense(lease, activationToken: activationToken)
                if let notPro = messages.leaseNotPro, !license.isLocallyPro {
                    state = resolvedFreeState(bridgeFailure: .rejected(notPro))
                } else {
                    state = .pro(source: .license)
                }
            } catch {
                state = resolvedFreeState(bridgeFailure: .rejected(messages.leaseNotSaved))
            }
        } catch let failure as ContinuityBridgeFailure {
            state = resolvedFreeState(bridgeFailure: failure)
        } catch {
            state = resolvedFreeState(bridgeFailure: .unreachable(error.localizedDescription))
        }
    }

    private func resolvedFreeState(bridgeFailure: ContinuityBridgeFailure?) -> ProResolutionState {
        if license.needsReconnect {
            return .needsReconnect
        }
        return .free(bridgeFailure)
    }

    private enum StoreKitAuthorization {
        case authorized
        case terminal(ContinuityBridgeFailure)
        case unreachable(ContinuityBridgeFailure)
    }

    private func authorizeStoreKitDevice() async -> StoreKitAuthorization {
        let deviceId = license.deviceId
        guard !deviceId.isEmpty else { return .unreachable(.unreachable("No local device id.")) }
        guard let proof = purchase.storeKitAuthorizationProof else {
            return .unreachable(.unreachable("No verified App Store transaction is available yet."))
        }
        do {
            let response = try await bridge.publishFromStoreKit(
                signedTransaction: proof.signedTransaction,
                deviceId: deviceId,
                publishBridge: storeKitPublishesBridge,
                signedMobileTransaction: proof.signedMobileTransaction
            )
            // Keeping the bridge is best effort; it never affects this device's Pro.
            if storeKitPublishesBridge, let bridgeToken = response.bridgeToken,
               !bridgeToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                do { try writeBridgeToken(bridgeToken) } catch { onBridgePublishFailure(error) }
            }
            purchase.recordServerVerifiedFullLicenseKey(response.licenseKey)
            guard let activationToken = response.activation?.activationToken,
                  let lease = response.activation?.lease else {
                return .unreachable(.rejected("The authorization response contained no device lease."))
            }
            try await license.persistLeasedLicense(lease, activationToken: activationToken)
            return .authorized
        } catch let failure as ContinuityBridgeFailure {
            switch failure {
            case .seatLimitReached, .sourceInactive:
                return .terminal(failure)
            case .noBridgeAvailable, .unreachable, .rejected:
                return .unreachable(failure)
            }
        } catch {
            return .unreachable(.unreachable(error.localizedDescription))
        }
    }

    private func publishLicenseBridge() async {
        let deviceId = license.deviceId
        guard !deviceId.isEmpty else { return }
        guard let token = license.activationToken,
              !token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return
        }
        do {
            let response = try await bridge.publishFromActivation(activationToken: token, deviceId: deviceId)
            guard let bridgeToken = response.bridgeToken,
                  !bridgeToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
            try writeBridgeToken(bridgeToken)
        } catch {
            onBridgePublishFailure(error)
        }
    }
}
#endif
