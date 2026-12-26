#if !os(watchOS)
import Foundation
import RightKitStore
import Observation

public struct LinkPairingMessages: Sendable {
    public var notSwitchedOn: String
    public var numberRequired: String
    public var saveFailed: String
    public var approvalKeyUnavailable: String

    public init(notSwitchedOn: String, numberRequired: String, saveFailed: String, approvalKeyUnavailable: String) {
        self.notSwitchedOn = notSwitchedOn
        self.numberRequired = numberRequired
        self.saveFailed = saveFailed
        self.approvalKeyUnavailable = approvalKeyUnavailable
    }
}

public enum LinkPairingOutcome: Sendable {
    case rejected
    case paired(scanned: Bool)
}

/// Pairing with a computer over the device link: code, confirmation number, saved config and granted scopes.
@MainActor
@Observable
public final class LinkPairingModel {
    public enum Phase: Equatable {
        case start
        case checking
        case confirm(LinkPairingPrompt)
        case pairing(LinkPairingPrompt)
        case paired(label: String, scopes: [LinkScope])
    }

    public static let numberLength = 8

    public private(set) var phase = Phase.start
    public private(set) var errorMessage: String?
    public private(set) var approvalKeyNote: String?

    @ObservationIgnored private var scanned = false
    @ObservationIgnored private let transport: any LinkTransport
    @ObservationIgnored private let messages: LinkPairingMessages
    @ObservationIgnored private let enrolApprovalKey: @MainActor () throws -> Void
    @ObservationIgnored private let report: @MainActor (LinkPairingOutcome) -> Void

    public init(
        messages: LinkPairingMessages,
        transport: any LinkTransport = DeviceLink.transport,
        enrolApprovalKey: @escaping @MainActor () throws -> Void,
        report: @escaping @MainActor (LinkPairingOutcome) -> Void
    ) {
        self.messages = messages
        self.transport = transport
        self.enrolApprovalKey = enrolApprovalKey
        self.report = report
    }

    public var isAvailable: Bool { DeviceLink.isEnabled && transport.isAvailable }

    public var unavailableReason: String? {
        if !DeviceLink.isEnabled {
            return messages.notSwitchedOn
        }
        if !transport.isAvailable {
            return LinkTransportError.notInBuild.message
        }
        return nil
    }

    public static func digits(_ typed: String) -> String {
        String(typed.filter(\.isNumber).prefix(numberLength))
    }

    public func begin(code: String, scanned: Bool) async {
        let text = code.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        guard isAvailable else {
            errorMessage = unavailableReason
            return
        }
        errorMessage = nil
        self.scanned = scanned
        phase = .checking
        do {
            let prompt = try await transport.beginPairing(code: text)
            phase = .confirm(prompt)
        } catch {
            phase = .start
            errorMessage = Self.message(for: error)
            report(.rejected)
        }
    }

    public func complete(number: String, save: @MainActor (DaemonConfig) -> Bool) async -> DaemonConfig? {
        guard case .confirm(let prompt) = phase else { return nil }
        let digits = number.filter(\.isNumber)
        guard digits.count == Self.numberLength else {
            errorMessage = messages.numberRequired
            return nil
        }
        errorMessage = nil
        phase = .pairing(prompt)
        do {
            let peer = try await transport.completePairing(id: prompt.id, code: digits)
            let config = DaemonConfig.linkComputer(peerID: peer.id, label: peer.name)
            guard save(config) else {
                try? await transport.unpair(peerID: peer.id)
                phase = .start
                errorMessage = messages.saveFailed
                return nil
            }
            let scopes = await grantedScopes(for: config)
            approvalKeyNote = enrolKey(scopes: scopes)
            phase = .paired(label: peer.name, scopes: scopes)
            report(.paired(scanned: scanned))
            return config
        } catch {
            phase = .confirm(prompt)
            errorMessage = Self.message(for: error)
            report(.rejected)
            return nil
        }
    }

    public func cancel() async {
        if case .confirm(let prompt) = phase { await transport.cancelPairing(id: prompt.id) }
        if case .pairing(let prompt) = phase { await transport.cancelPairing(id: prompt.id) }
        phase = .start
        errorMessage = nil
    }

    public func reset() {
        phase = .start
        errorMessage = nil
        approvalKeyNote = nil
    }

    private func grantedScopes(for config: DaemonConfig) async -> [LinkScope] {
        guard let client = DaemonClientFactory.client(for: config) as? LinkSessionClient else { return [] }
        return (try? await client.grantedScopes()) ?? []
    }

    private func enrolKey(scopes: [LinkScope]) -> String? {
        guard scopes.contains(.approve) else { return nil }
        do {
            try enrolApprovalKey()
            return nil
        } catch {
            return messages.approvalKeyUnavailable
        }
    }

    private static func message(for error: Error) -> String {
        if let known = error as? LinkTransportError { return known.message }
        return error.localizedDescription
    }
}

extension LinkPairingModel {
    public var isChecking: Bool { phase == .checking }

    public var isPairing: Bool {
        if case .pairing = phase { return true }
        return false
    }

    public func canBegin(code: String) -> Bool { !isChecking && ComposerSubmission.canSend(code) }

    public func canComplete(number: String) -> Bool { number.count == Self.numberLength && !isPairing }
}
#endif
