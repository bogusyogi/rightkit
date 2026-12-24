import Foundation

public enum FunnelStep: String, CaseIterable, Sendable {
    case launched
    case pairingPresented = "pairing_presented"
    case pairingSucceeded = "pairing_succeeded"
    case pairingFailed = "pairing_failed"
    case pairingSkipped = "pairing_skipped"
    case firstSessionStarted = "first_session_started"
    case firstMessageSent = "first_message_sent"
    case onboardingCompleted = "onboarding_completed"
}

public struct FunnelProperties: Equatable, Sendable {
    public enum PairingMethod: String, Sendable {
        case qrCode = "qr_code"
        case manualEntry = "manual_entry"
        case nearbyDiscovery = "nearby_discovery"
    }

    public enum FailureReason: String, Sendable {
        case timeout
        case rejected
        case networkError = "network_error"
        case invalidCode = "invalid_code"
        case other
    }

    public var pairingMethod: PairingMethod?
    public var failureReason: FailureReason?
    public var elapsedSeconds: Int?

    public init(
        pairingMethod: PairingMethod? = nil,
        failureReason: FailureReason? = nil,
        elapsedSeconds: Int? = nil
    ) {
        self.pairingMethod = pairingMethod
        self.failureReason = failureReason
        self.elapsedSeconds = elapsedSeconds.map { max(0, min($0, 24 * 60 * 60)) }
    }
}

public struct FunnelEvent: Equatable, Sendable {
    public let step: FunnelStep
    public let installID: String
    public let properties: FunnelProperties
    public let timestamp: Date

    public init(
        step: FunnelStep,
        installID: String,
        properties: FunnelProperties,
        timestamp: Date
    ) {
        self.step = step
        self.installID = installID
        self.properties = properties
        self.timestamp = timestamp
    }
}

public protocol FunnelSink: Sendable {
    func record(_ event: FunnelEvent)
}

public struct FunnelRecorder: Sendable {
    private let sink: FunnelSink
    private let installID: @Sendable () -> String
    private let now: @Sendable () -> Date

    public init(
        sink: FunnelSink,
        installID: @escaping @Sendable () -> String,
        now: @escaping @Sendable () -> Date = Date.init
    ) {
        self.sink = sink
        self.installID = installID
        self.now = now
    }

    public func record(_ step: FunnelStep, properties: FunnelProperties = .init()) {
        let event = FunnelEvent(
            step: step,
            installID: installID(),
            properties: properties,
            timestamp: now()
        )
        sink.record(event)
    }

    /// Records `step` at most once per install, with the seconds since `startedAt`.
    public func recordOnce(_ step: FunnelStep, key: String, startedAt: Date) {
        guard OnceRecord.claim(step.rawValue, key: key) else { return }
        let elapsed = Int(Date().timeIntervalSince(startedAt))
        record(step, properties: FunnelProperties(elapsedSeconds: elapsed))
    }
}

/// Passes events on only while the host's consent flag is set.
public final class ConsentGatedFunnelSink: FunnelSink {
    private let consentKey: String
    private let sinks: [any FunnelSink]

    public init(consentKey: String, sinks: [any FunnelSink]) {
        self.consentKey = consentKey
        self.sinks = sinks
    }

    public func record(_ event: FunnelEvent) {
        guard UserDefaults.standard.bool(forKey: consentKey) else { return }
        for sink in sinks { sink.record(event) }
    }
}

public final class LogLineFunnelSink: FunnelSink {
    private let write: @Sendable (String) -> Void

    public init(write: @escaping @Sendable (String) -> Void) {
        self.write = write
    }

    public func record(_ event: FunnelEvent) {
        var line = "analytics: \(event.step.rawValue)"
        if let method = event.properties.pairingMethod { line += " method=\(method.rawValue)" }
        if let reason = event.properties.failureReason { line += " reason=\(reason.rawValue)" }
        if let elapsed = event.properties.elapsedSeconds { line += " elapsed=\(elapsed)" }
        write(line)
    }
}

public final class HTTPFunnelSink: FunnelSink {
    private let endpoint: @Sendable () -> URL
    private let isSuppressed: @Sendable () -> Bool
    private let onFailure: @Sendable (Int?) -> Void

    public init(
        endpoint: @escaping @Sendable () -> URL,
        isSuppressed: @escaping @Sendable () -> Bool,
        onFailure: @escaping @Sendable (Int?) -> Void
    ) {
        self.endpoint = endpoint
        self.isSuppressed = isSuppressed
        self.onFailure = onFailure
    }

    public func record(_ event: FunnelEvent) {
        if isSuppressed() { return }
        let body: [String: Any] = [
            "schema_version": 1,
            "install_id": event.installID,
            "step": event.step.rawValue,
            "occurred_at": ISO8601DateFormatter().string(from: event.timestamp),
            "pairing_method": event.properties.pairingMethod?.rawValue ?? NSNull(),
            "failure_reason": event.properties.failureReason?.rawValue ?? NSNull(),
            "elapsed_seconds": event.properties.elapsedSeconds ?? NSNull()
        ]
        JSONEventDelivery.post(body, to: endpoint(), onFailure: onFailure)
    }
}

extension HTTPFunnelSink {
    /// A UI QA run must not report to the real backend: true when `qaKey` is "1" and no other backend is named.
    public static func isSuppressedForQA(_ environment: [String: String], qaKey: String, backendKey: String) -> Bool {
        environment[qaKey] == "1" && environment[backendKey] == nil
    }
}
