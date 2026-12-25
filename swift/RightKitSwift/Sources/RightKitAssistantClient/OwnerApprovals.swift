import CryptoKit
import Foundation
import RightKitMeshClient
import RightKitPresentation

public struct HeldApproval: Identifiable, Sendable, Hashable {
    public let id: String
    public let kind: String
    public let scope: String
    public let origin: String
    public let bind: String
    public let summary: String
    public let created: Date

    public init(id: String, kind: String, scope: String, origin: String, bind: String, summary: String, created: Date) {
        self.id = id
        self.kind = kind
        self.scope = scope
        self.origin = origin
        self.bind = bind
        self.summary = summary
        self.created = created
    }

    /// The short form of the binding, for the owner to compare.
    public var fingerprint: String { String(bind.prefix(8)) }
}

public struct PhoneSchedule: Identifiable, Sendable, Hashable {
    public let id: String
    public let label: String
    public let misfire: String
    public let runs: [Int64]
    public let engineDigest: String

    public init(id: String, label: String, misfire: String, runs: [Int64], engineDigest: String) {
        self.id = id
        self.label = label
        self.misfire = misfire
        self.runs = runs
        self.engineDigest = engineDigest
    }

    public var nextRuns: [Date] { runs.map { Date(timeIntervalSince1970: Double($0)) } }

    /// Nil when the computer names no policy this build knows.
    public var misfirePolicy: ScheduleMisfire? { ScheduleMisfire(rawValue: misfire) }
}

public struct PhoneRule: Identifiable, Sendable, Hashable {
    public let id: String
    public let revision: Int
    public let summary: String

    public init(id: String, revision: Int, summary: String) {
        self.id = id
        self.revision = revision
        self.summary = summary
    }
}

public struct OwnerChallenge: Sendable, Equatable {
    public let requestID: String
    public let digest: String
    public let nonce: String
    public let expiresMs: UInt64
    public let computerDevice: String
    public let phoneDevice: String
    public var device: String?
    public var tag: String?

    public init(
        requestID: String, digest: String, nonce: String, expiresMs: UInt64, computerDevice: String, phoneDevice: String,
        device: String? = nil, tag: String? = nil
    ) {
        self.requestID = requestID
        self.digest = digest
        self.nonce = nonce
        self.expiresMs = expiresMs
        self.computerDevice = computerDevice
        self.phoneDevice = phoneDevice
        self.device = device
        self.tag = tag
    }
}

public struct ActTarget: Identifiable, Sendable, Hashable {
    public let deviceID: String
    public let name: String
    public let capabilities: [String]
    public let fresh: Bool
    public var id: String { deviceID }

    public init(deviceID: String, name: String, capabilities: [String], fresh: Bool) {
        self.deviceID = deviceID
        self.name = name
        self.capabilities = capabilities
        self.fresh = fresh
    }
}

/// The labels the host's computers verify: the tag leading each signed message and the first line of each digest.
public struct OwnerSigningDomains: Sendable {
    public let heldTag: String
    public let scheduleTag: String
    public let ruleTag: String
    public let actTag: String
    public let relayTag: String
    public let inboxTag: String
    public let heldDigestDomain: String
    public let scheduleDigestDomain: String
    public let ruleDigestDomain: String
    public let actDigestDomain: String
    public let relayDigestDomain: String
    public let inboxDigestDomain: String

    public init(
        heldTag: String, scheduleTag: String, ruleTag: String, actTag: String, relayTag: String, inboxTag: String,
        heldDigestDomain: String, scheduleDigestDomain: String, ruleDigestDomain: String, actDigestDomain: String,
        relayDigestDomain: String, inboxDigestDomain: String
    ) {
        self.heldTag = heldTag
        self.scheduleTag = scheduleTag
        self.ruleTag = ruleTag
        self.actTag = actTag
        self.relayTag = relayTag
        self.inboxTag = inboxTag
        self.heldDigestDomain = heldDigestDomain
        self.scheduleDigestDomain = scheduleDigestDomain
        self.ruleDigestDomain = ruleDigestDomain
        self.actDigestDomain = actDigestDomain
        self.relayDigestDomain = relayDigestDomain
        self.inboxDigestDomain = inboxDigestDomain
    }

    private static func hex(_ digest: SHA256.Digest) -> String { digest.map { String(format: "%02x", $0) }.joined() }

    public func heldDigest(_ item: HeldApproval) -> String {
        var data = Data()
        for part in [heldDigestDomain, item.kind, item.scope, item.origin, item.bind, item.summary] {
            let bytes = Data(part.utf8)
            var length = UInt64(bytes.count).bigEndian
            withUnsafeBytes(of: &length) { data.append(contentsOf: $0) }
            data.append(bytes)
        }
        return Self.hex(SHA256.hash(data: data))
    }

    public func scheduleDigest(_ schedule: PhoneSchedule) -> String {
        let text = "\(scheduleDigestDomain)\nid:\(schedule.id)\nlabel:\(schedule.label)\nmisfire:\(schedule.misfire)\n"
            + "runs:\(schedule.runs.map(String.init).joined(separator: ","))\nengine:\(schedule.engineDigest)"
        return Self.hex(SHA256.hash(data: Data(text.utf8)))
    }

    public func ruleDigest(_ rule: PhoneRule) -> String {
        Self.hex(SHA256.hash(data: Data("\(ruleDigestDomain)\nid:\(rule.id)\nrevision:\(rule.revision)\nsummary:\(rule.summary)".utf8)))
    }

    public func actDigest(clientID: String, request: String) -> String {
        Self.hex(SHA256.hash(data: Data("\(actDigestDomain)\nclient:\(clientID)\nrequest:\(request)".utf8)))
    }

    public func relayDigest(target: String, clientID: String, request: String) -> String {
        Self.hex(SHA256.hash(data: Data("\(relayDigestDomain)\ntarget:\(target)\nclient:\(clientID)\nrequest:\(request)".utf8)))
    }

    public static func ownerMessage(tag: String, challenge: OwnerChallenge) -> Data {
        var out = Data()
        let parts = [tag, challenge.computerDevice, challenge.phoneDevice, challenge.requestID, challenge.digest,
                     challenge.nonce, String(challenge.expiresMs)]
        for part in parts {
            let bytes = Data(part.utf8)
            var length = UInt64(bytes.count).littleEndian
            withUnsafeBytes(of: &length) { out.append(contentsOf: $0) }
            out.append(bytes)
        }
        return out
    }
}

private struct ChallengeReply: Decodable {
    let requestId: String
    let digest: String
    let nonce: String
    let expiresMs: UInt64
    let computerDevice: String?
    let phoneDevice: String?
    let device: String?
    let tag: String?
}

private struct TargetList: Decodable {
    struct Row: Decodable {
        let deviceId: String
        let name: String?
        let capabilities: [String]?
        let fresh: Bool?
    }
    let targets: [Row]
}

private struct HeldList: Decodable {
    struct Row: Decodable {
        let id: String
        let kind: String
        let scope: String
        let origin: String
        let bind: String
        let summary: String
        let created: UInt64?
    }
    let approvals: [Row]
}

private struct ScheduleList: Decodable {
    struct Row: Decodable {
        let id: String
        let label: String?
        let misfire: String?
        let nextRuns: [Int64]?
        let engineDigest: String
    }
    let schedules: [Row]
}

private struct RuleList: Decodable {
    struct Row: Decodable {
        let id: String
        let revision: Int
        let summary: String
    }
    let rules: [Row]
}

private struct Ack: Decodable {}

private struct TaskStarted: Decodable { let taskId: String }

private struct TaskAnswer: Decodable {
    let status: String
    let finished: Bool
    let text: String?
    let error: String?
    let errorCode: String?

    private enum Keys: String, CodingKey { case status, finished, text, error }
    private struct Body: Decodable {
        let message: String
        let code: String
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        status = try c.decode(String.self, forKey: .status)
        finished = try c.decode(Bool.self, forKey: .finished)
        text = try c.decodeIfPresent(String.self, forKey: .text)
        let body = try c.decodeIfPresent(Body.self, forKey: .error)
        error = body?.message
        errorCode = body?.code
    }
}

extension MeshChatClient {
    private func ownerChallenge(_ peer: Peer, _ method: String, _ params: [String: Any]) async throws -> OwnerChallenge {
        let got: ChallengeReply = try await call(peer, method, params: params, timeout: 30)
        return OwnerChallenge(
            requestID: got.requestId, digest: got.digest, nonce: got.nonce, expiresMs: got.expiresMs,
            computerDevice: got.computerDevice ?? peer.id, phoneDevice: got.phoneDevice ?? "",
            device: got.device, tag: got.tag)
    }

    private static func signed(_ params: [String: Any], _ signature: AdminSignature) -> [String: Any] {
        var out = params
        out["sig"] = signature.sig
        out["nonce"] = signature.nonce
        out["keyId"] = signature.keyID
        return out
    }

    public func heldList(peer: Peer) async throws -> [HeldApproval] {
        let list: HeldList = try await call(peer, "held.list", params: [:], timeout: 20)
        return list.approvals.map {
            HeldApproval(id: $0.id, kind: $0.kind, scope: $0.scope, origin: $0.origin, bind: $0.bind, summary: $0.summary,
                         created: Date(timeIntervalSince1970: Double($0.created ?? 0)))
        }
    }

    public func heldChallenge(peer: Peer, id: String) async throws -> OwnerChallenge {
        try await ownerChallenge(peer, "held.challenge", ["id": id])
    }

    public func heldApprove(peer: Peer, id: String, signature: AdminSignature) async throws {
        let _: Ack = try await call(peer, "held.approve", params: Self.signed(["id": id], signature), timeout: 30)
    }

    public func heldDeny(peer: Peer, id: String) async throws {
        let _: Ack = try await call(peer, "held.deny", params: ["id": id], timeout: 20)
    }

    public func schedulesPending(peer: Peer) async throws -> [PhoneSchedule] {
        let list: ScheduleList = try await call(peer, "schedule.pending", params: [:], timeout: 20)
        return list.schedules.map {
            PhoneSchedule(id: $0.id, label: $0.label ?? "", misfire: $0.misfire ?? "", runs: $0.nextRuns ?? [],
                          engineDigest: $0.engineDigest)
        }
    }

    public func scheduleChallenge(peer: Peer, id: String) async throws -> OwnerChallenge {
        try await ownerChallenge(peer, "schedule.confirm.challenge", ["id": id])
    }

    public func scheduleConfirm(peer: Peer, id: String, signature: AdminSignature) async throws {
        let _: Ack = try await call(peer, "schedule.confirm", params: Self.signed(["id": id], signature), timeout: 30)
    }

    public func rulesPending(peer: Peer) async throws -> [PhoneRule] {
        let list: RuleList = try await call(peer, "rule.pending", params: [:], timeout: 20)
        return list.rules.map { PhoneRule(id: $0.id, revision: $0.revision, summary: $0.summary) }
    }

    public func ruleChallenge(peer: Peer, id: String) async throws -> OwnerChallenge {
        try await ownerChallenge(peer, "rule.approve.challenge", ["id": id])
    }

    public func ruleApprove(peer: Peer, rule: PhoneRule, signature: AdminSignature) async throws {
        let params = Self.signed(["id": rule.id, "revision": rule.revision], signature)
        let _: Ack = try await call(peer, "rule.approve", params: params, timeout: 30)
    }

    public func actTargets(peer: Peer) async throws -> [ActTarget] {
        let list: TargetList = try await call(peer, "act.targets", params: [:], timeout: 20)
        return list.targets.map {
            ActTarget(deviceID: $0.deviceId, name: $0.name ?? $0.deviceId, capabilities: $0.capabilities ?? [],
                      fresh: $0.fresh ?? false)
        }
    }

    public func actChallenge(peer: Peer, request: String, clientID: String, device: String?) async throws -> OwnerChallenge {
        var params: [String: Any] = ["request": request, "clientMsgId": clientID]
        if let device { params["device"] = device }
        return try await ownerChallenge(peer, "act.challenge", params)
    }

    public func actStart(peer: Peer, request: String, clientID: String, device: String?, expiresMs: UInt64,
                  signature: AdminSignature) async throws -> String {
        var base: [String: Any] = ["request": request, "clientMsgId": clientID]
        if let device {
            base["device"] = device
            base["expiresMs"] = expiresMs
        }
        let params = Self.signed(base, signature)
        let started: TaskStarted = try await call(peer, "act.start", params: params, timeout: 60)
        return started.taskId
    }

    public func actResult(peer: Peer, taskID: String) async throws -> AskResult {
        let answer: TaskAnswer = try await call(peer, "act.result", params: ["taskId": taskID], timeout: 30)
        return AskResult(status: answer.status, finished: answer.finished, text: answer.text, error: answer.error,
                         errorCode: answer.errorCode)
    }

    public func actCancel(peer: Peer, taskID: String) async throws {
        let _: Ack = try await call(peer, "act.cancel", params: ["taskId": taskID], timeout: 30)
    }
}
