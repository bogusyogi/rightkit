#if !os(watchOS)
// Which onboarding funnel event each pairing outcome records.
import RightKitAgentClient
import RightKitDiagnostics

extension LinkPairingOutcome {
    public var funnelStep: FunnelStep {
        switch self {
        case .rejected: return .pairingFailed
        case .paired: return .pairingSucceeded
        }
    }

    public var funnelProperties: FunnelProperties {
        switch self {
        case .rejected: return .init(failureReason: .rejected)
        case .paired(let scanned): return .init(pairingMethod: scanned ? .qrCode : .manualEntry)
        }
    }

    /// `paired` runs before a success is recorded.
    @MainActor
    public func record(in funnel: FunnelRecorder, paired: @MainActor () -> Void) {
        if case .paired = self { paired() }
        funnel.record(funnelStep, properties: funnelProperties)
    }
}

extension CloudPairingOutcome {
    public var funnelStep: FunnelStep {
        switch self {
        case .unreachable, .saveFailed: return .pairingFailed
        case .paired: return .pairingSucceeded
        }
    }

    public var funnelProperties: FunnelProperties {
        switch self {
        case .unreachable: return .init(failureReason: .networkError)
        case .saveFailed: return .init(failureReason: .other)
        case .paired(let scanned): return .init(pairingMethod: scanned ? .qrCode : .manualEntry)
        }
    }

    public func record(in funnel: FunnelRecorder) {
        funnel.record(funnelStep, properties: funnelProperties)
    }
}
#endif
