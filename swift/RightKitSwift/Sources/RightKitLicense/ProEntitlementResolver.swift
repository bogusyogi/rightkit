import Foundation
#if canImport(Combine)
import Combine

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

    private let license: LicenseController
    private let purchase: any ProPurchaseAuthorizing
    private let bridge: ContinuityBridgeClient
    private let publicKeyBase64url: String
    private let isSyncEnabled: () -> Bool
    private let readBridgeToken: () -> String?
    private let writeBridgeToken: (String) throws -> Void
    private let onBridgePublishFailure: (Error) -> Void
    private let storeKitPublishesBridge: Bool
    private let requiresAllowedScope: Bool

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
        self.license = license
        self.purchase = purchase
        self.bridge = bridge
        self.publicKeyBase64url = publicKeyBase64url
        self.isSyncEnabled = isSyncEnabled
        self.readBridgeToken = readBridgeToken
        self.writeBridgeToken = writeBridgeToken
        self.onBridgePublishFailure = onBridgePublishFailure
        self.storeKitPublishesBridge = storeKitPublishesBridge
        self.requiresAllowedScope = requiresAllowedScope
    }

    public func resolve() async {
        guard !isResolving else { return }
        isResolving = true
        defer { isResolving = false }

        let storeKitPurchasePresent = purchase.hasActivePurchase
        let licenseLocallyPro = requiresAllowedScope ? license.isProWithinAllowedScopes : license.isProCandidate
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
        let deviceId = license.client.configuration.deviceID()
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
                let stored = try verifiedLicense(lease, activationToken: activationToken, deviceId: deviceId)
                try await license.persist(stored)
                state = .pro(source: .license)
            } catch {
                state = resolvedFreeState(bridgeFailure: .rejected("Could not save the device entitlement locally."))
            }
        } catch let failure as ContinuityBridgeFailure {
            state = resolvedFreeState(bridgeFailure: failure)
        } catch {
            state = resolvedFreeState(bridgeFailure: .unreachable(error.localizedDescription))
        }
    }

    private func verifiedLicense(_ lease: LicenseLeaseEnvelope, activationToken: String, deviceId: String) throws -> StoredLicense {
        try LicenseActivationClient.license(
            fromLease: lease, activationToken: activationToken, deviceId: deviceId,
            publicKeyBase64url: publicKeyBase64url
        )
    }

    private func resolvedFreeState(bridgeFailure: ContinuityBridgeFailure?) -> ProResolutionState {
        if requiresAllowedScope ? license.needsReconnectWithinAllowedScopes : license.needsReconnect {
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
        let deviceId = license.client.configuration.deviceID()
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
            let stored = try verifiedLicense(lease, activationToken: activationToken, deviceId: deviceId)
            try await license.persist(stored)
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
        let deviceId = license.client.configuration.deviceID()
        guard !deviceId.isEmpty else { return }
        guard let token = license.license?.activationToken,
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
