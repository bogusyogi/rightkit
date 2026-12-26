#if !os(watchOS)
import Foundation

extension Sequence where Element == DiagnosticCheck {
    /// True when any check is a warning or a failure.
    public var looksDegraded: Bool { contains { $0.status != .pass } }
}

public struct DiagnosticCheck: Identifiable, Equatable, Sendable {
    public enum Status: Equatable, Sendable, CustomStringConvertible {
        case pass
        case warn
        case fail

        public var description: String {
            switch self {
            case .pass: return "pass"
            case .warn: return "warn"
            case .fail: return "fail"
            }
        }
    }

    public let id: String
    public let title: String
    public let status: Status
    public let detail: String
    public let recoveryHint: String?
    public let opensSystemSettings: Bool

    public init(
        id: String,
        title: String,
        status: Status,
        detail: String,
        recoveryHint: String? = nil,
        opensSystemSettings: Bool = false
    ) {
        self.id = id
        self.title = title
        self.status = status
        self.detail = detail
        self.recoveryHint = recoveryHint
        self.opensSystemSettings = opensSystemSettings
    }
}

/// The titles, details and recovery hints of the connection checks. The host supplies all of them.
public struct ConnectionDiagnosticsCopy: Sendable {
    public var pairingTitle: String
    public var notPairedDetail: String
    public var notPairedHint: String
    public var pairedDetail: @Sendable (_ label: String, _ origin: String) -> String
    public var endpointTitle: String
    public var invalidEndpointDetail: @Sendable (_ base: String) -> String
    public var invalidEndpointHint: String
    public var transportTitle: String
    public var encryptedDetail: String
    public var unencryptedDetail: String
    public var unencryptedHint: String
    public var connectionTitle: String
    public var onlineDetail: String
    public var connectingDetail: String
    public var connectingHint: String
    public var offlineHint: String
    public var unauthorizedDetail: String
    public var unauthorizedHint: String
    public var cancelledDetail: String

    public init(
        pairingTitle: String,
        notPairedDetail: String,
        notPairedHint: String,
        pairedDetail: @escaping @Sendable (_ label: String, _ origin: String) -> String,
        endpointTitle: String,
        invalidEndpointDetail: @escaping @Sendable (_ base: String) -> String,
        invalidEndpointHint: String,
        transportTitle: String,
        encryptedDetail: String,
        unencryptedDetail: String,
        unencryptedHint: String,
        connectionTitle: String,
        onlineDetail: String,
        connectingDetail: String,
        connectingHint: String,
        offlineHint: String,
        unauthorizedDetail: String,
        unauthorizedHint: String,
        cancelledDetail: String
    ) {
        self.pairingTitle = pairingTitle
        self.notPairedDetail = notPairedDetail
        self.notPairedHint = notPairedHint
        self.pairedDetail = pairedDetail
        self.endpointTitle = endpointTitle
        self.invalidEndpointDetail = invalidEndpointDetail
        self.invalidEndpointHint = invalidEndpointHint
        self.transportTitle = transportTitle
        self.encryptedDetail = encryptedDetail
        self.unencryptedDetail = unencryptedDetail
        self.unencryptedHint = unencryptedHint
        self.connectionTitle = connectionTitle
        self.onlineDetail = onlineDetail
        self.connectingDetail = connectingDetail
        self.connectingHint = connectingHint
        self.offlineHint = offlineHint
        self.unauthorizedDetail = unauthorizedDetail
        self.unauthorizedHint = unauthorizedHint
        self.cancelledDetail = cancelledDetail
    }
}

public enum ConnectionDiagnosticsRunner {
    public static func run(
        daemon: DaemonConfig?,
        lifecycle: ConnectionLifecycleState,
        copy: ConnectionDiagnosticsCopy
    ) -> [DiagnosticCheck] {
        guard let daemon else {
            return [
                DiagnosticCheck(
                    id: "pairing",
                    title: copy.pairingTitle,
                    status: .fail,
                    detail: copy.notPairedDetail,
                    recoveryHint: copy.notPairedHint
                )
            ]
        }
        return [
            DiagnosticCheck(
                id: "pairing",
                title: copy.pairingTitle,
                status: .pass,
                detail: copy.pairedDetail(daemon.label, daemon.origin)
            ),
            endpointCheck(daemon, copy),
            transportCheck(daemon, copy),
            connectionCheck(lifecycle, copy)
        ]
    }

    private static func endpointCheck(_ daemon: DaemonConfig, _ copy: ConnectionDiagnosticsCopy) -> DiagnosticCheck {
        if DaemonConfig.isValidBase(daemon.base) {
            return DiagnosticCheck(id: "endpoint", title: copy.endpointTitle, status: .pass, detail: daemon.base)
        }
        return DiagnosticCheck(
            id: "endpoint",
            title: copy.endpointTitle,
            status: .fail,
            detail: copy.invalidEndpointDetail(daemon.base),
            recoveryHint: copy.invalidEndpointHint
        )
    }

    private static func transportCheck(_ daemon: DaemonConfig, _ copy: ConnectionDiagnosticsCopy) -> DiagnosticCheck {
        if daemon.usesTLS {
            return DiagnosticCheck(id: "transport", title: copy.transportTitle, status: .pass, detail: copy.encryptedDetail)
        }
        return DiagnosticCheck(
            id: "transport",
            title: copy.transportTitle,
            status: .warn,
            detail: copy.unencryptedDetail,
            recoveryHint: copy.unencryptedHint
        )
    }

    private static func connectionCheck(
        _ lifecycle: ConnectionLifecycleState,
        _ copy: ConnectionDiagnosticsCopy
    ) -> DiagnosticCheck {
        func check(
            _ status: DiagnosticCheck.Status,
            _ detail: String,
            hint: String? = nil,
            opensSystemSettings: Bool = false
        ) -> DiagnosticCheck {
            DiagnosticCheck(
                id: "connection", title: copy.connectionTitle, status: status, detail: detail,
                recoveryHint: hint, opensSystemSettings: opensSystemSettings
            )
        }
        switch lifecycle {
        case .online:
            return check(.pass, copy.onlineDetail)
        case .connecting, .idle:
            return check(.warn, copy.connectingDetail, hint: copy.connectingHint)
        case .offline(let message):
            return check(
                .fail, message, hint: copy.offlineHint,
                opensSystemSettings: message.localizedCaseInsensitiveContains("local network")
            )
        case .unauthorized:
            return check(.fail, copy.unauthorizedDetail, hint: copy.unauthorizedHint)
        case .cancelled:
            return check(.warn, copy.cancelledDetail)
        }
    }
}
#endif
