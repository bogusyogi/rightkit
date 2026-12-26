#if !os(watchOS)
import Foundation
import Security

enum LinkWire {
    static let peerScheme = "link"
    static let maxFrameBytes = 262_144
}

public enum LinkScope: String, Codable, CaseIterable, Sendable {
    case read
    case steer
    case start
    case approve
}

enum LinkMethod: String, Sendable {
    case status = "daemon.status"
    case sessionList = "session.list"
    case sessionEvents = "session.events"
    case sessionHistory = "session.history"
    case sessionReplay = "session.replay"
    case sessionPending = "session.pending"
    case orchestrationSettings = "settings.orchestration.get"
    case scheduleList = "schedule.list"
    case scheduleRuns = "schedule.runs"
    case sessionMessage = "session.message"
    case sessionSteer = "session.steer"
    case sessionInterrupt = "session.interrupt"
    case sessionAnswer = "session.answer"
    case sessionSetModel = "session.set_model"
    case schedulePause = "schedule.pause"
    case scheduleResume = "schedule.resume"
    case sessionCreate = "session.create"
    case scheduleCreate = "schedule.create"
    case scheduleRun = "schedule.run"
    case sessionDelete = "session.delete"
    case scheduleDelete = "schedule.delete"
    case sessionApproveTool = "session.approve_tool"
    case sessionResolvePlan = "session.resolve_plan"
    case pushRegister = "push.register"

    var scope: LinkScope {
        switch self {
        case .status, .sessionList, .sessionEvents, .sessionHistory, .sessionReplay, .sessionPending,
             .orchestrationSettings, .scheduleList, .scheduleRuns:
            return .read
        case .sessionMessage, .sessionSteer, .sessionInterrupt, .sessionAnswer, .sessionSetModel,
             .schedulePause, .scheduleResume, .pushRegister:
            return .steer
        case .sessionCreate, .scheduleCreate, .scheduleRun:
            return .start
        case .sessionDelete, .scheduleDelete, .sessionApproveTool, .sessionResolvePlan:
            return .approve
        }
    }

    var changesState: Bool { scope != .read }
}

struct LinkEmptyParams: Encodable, Sendable {}

struct LinkSessionParams<Body: Encodable & Sendable>: Encodable, Sendable {
    let sessionId: String
    let body: Body
}

struct LinkSessionQuery: Encodable, Sendable {
    let sessionId: String
    let after: Int?
    let limit: Int?

    init(sessionId: String, after: Int? = nil, limit: Int? = nil) {
        self.sessionId = sessionId
        self.after = after
        self.limit = limit
    }
}

struct LinkRequestFrame<Params: Encodable & Sendable>: Encodable, Sendable {
    let method: String
    let params: Params
    let requestId: String
    let expiresMs: UInt64
}

enum LinkFrameError: Error, Equatable, Sendable {
    case noRandomBytes
    case tooLarge
    case encoding(String)
}

enum LinkFrames {
    static func requestID() throws -> String {
        var bytes = [UInt8](repeating: 0, count: 16)
        guard SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess else {
            throw LinkFrameError.noRandomBytes
        }
        return bytes.map { String(format: "%02x", $0) }.joined()
    }

    static func nowMs() -> UInt64 {
        UInt64(Date().timeIntervalSince1970 * 1000)
    }

    static func line<Params: Encodable & Sendable>(
        _ method: LinkMethod, params: Params, expiresInSeconds: TimeInterval
    ) throws -> Data {
        let frame = LinkRequestFrame(
            method: method.rawValue,
            params: params,
            requestId: try requestID(),
            expiresMs: nowMs() + UInt64(max(1, expiresInSeconds.rounded(.up)) * 1000)
        )
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        var data: Data
        do {
            data = try encoder.encode(frame)
        } catch {
            throw LinkFrameError.encoding(error.localizedDescription)
        }
        data.append(0x0A)
        guard data.count <= LinkWire.maxFrameBytes else { throw LinkFrameError.tooLarge }
        return data
    }
}

struct LinkEnvelope<Result: Decodable>: Decodable {
    let ok: Bool
    let result: Result?
    let code: String?
    let message: String?
    let retryable: Bool?
}

struct LinkEmptyResult: Decodable, Sendable {}

struct LinkRefusal: Error, LocalizedError, Equatable, Sendable {
    let code: String
    let message: String
    let retryable: Bool

    var errorDescription: String? { message }

    var isRevoked: Bool {
        ["device_revoked", "not_paired", "device_unknown", "device_inactive"].contains(code)
    }

    var daemonError: DaemonError {
        if isRevoked { return .http(status: 403, body: code) }
        if code == "unauthorized" { return .http(status: 401, body: code) }
        if code == "session_not_live" { return .transport(StreamBounds.notLiveText) }
        return .transport(AgentClient.configuration.text.refusal(code, message))
    }
}

extension LinkRefusal {
    private struct Probe: Decodable {
        let ok: Bool?
        let code: String?
        let message: String?
        let retryable: Bool?
    }

    static func fromFrame(_ data: Data) -> LinkRefusal? {
        guard let probe = try? JSONDecoder().decode(Probe.self, from: data), probe.ok == false else { return nil }
        return LinkRefusal(code: probe.code ?? "failed", message: probe.message ?? "", retryable: probe.retryable ?? false)
    }
}

struct DaemonStatusReply: Decodable, Sendable {
    let version: String?
    let contractVersion: Int?
    let protocolVersion: Int?
    let scopes: [String]?

    var grantedScopes: [LinkScope] {
        (scopes ?? []).compactMap(LinkScope.init(rawValue:))
    }
}

struct WireRefusal: Error, Equatable, Sendable, LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

struct WireCompatibility: Equatable, Sendable {
    let contract: ClosedRange<Int>
    let protocolRange: ClosedRange<Int>

    static let link = WireCompatibility(contract: 2...2, protocolRange: 1...1)

    static var http: WireCompatibility {
        AgentClient.configuration.wireRevision2
            ? WireCompatibility(contract: 2...2, protocolRange: 1...1)
            : WireCompatibility(contract: 1...1, protocolRange: 1...1)
    }

    static var appVersion: String {
        (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "unknown"
    }

    func check(contractVersion: Int?, protocolVersion: Int?, engineVersion: String?) -> WireRefusal? {
        let engine = engineVersion ?? "unknown"
        if let contractVersion, contract.contains(contractVersion),
           let protocolVersion, protocolRange.contains(protocolVersion) {
            return nil
        }
        let contractText = contractVersion.map(String.init) ?? "unknown"
        let protocolText = protocolVersion.map(String.init) ?? "unknown"
        let appContract = rangeText(contract)
        let appProtocol = rangeText(protocolRange)
        if let contractVersion, contract.contains(contractVersion) {
            return WireRefusal(
                message: AgentClient.configuration.text.protocolMismatch(
                    appProtocol, protocolText, Self.appVersion, engine
                )
            )
        }
        return WireRefusal(
            message: AgentClient.configuration.text.contractMismatch(appContract, contractText, Self.appVersion, engine)
        )
    }

    private func rangeText(_ range: ClosedRange<Int>) -> String {
        range.lowerBound == range.upperBound ? String(range.lowerBound) : "\(range.lowerBound) to \(range.upperBound)"
    }
}
#endif
