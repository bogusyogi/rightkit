#if !os(watchOS)
import Foundation
import RightKitApprovals

private struct LinkMessageBody: Encodable, Sendable {
    let text: String
    let nonce: String
}

private struct LinkSteerBody: Encodable, Sendable { let text: String }

private struct LinkModelBody: Encodable, Sendable { let model: String }

private struct LinkAnswerBody: Encodable, Sendable {
    let questionId: String
    let answers: [String: String]
}

private struct LinkCreateBody: Encodable, Sendable {
    let workspaceId: String
    let title: String
}

private struct LinkPushRegistration: Encodable, Sendable {
    let token: String
    let environment: String
    let bundleId: String
}

private struct LinkCreatedSession: Decodable, Sendable { let id: String }

private struct LinkSendResult: Decodable, Sendable { let delivery: MessageDeliveryReceipt? }

private struct LinkHistoryResult: Decodable {
    let events: [ProtocolEvent]

    private struct Wrapper: Decodable { let events: [ProtocolEvent] }

    init(from decoder: Decoder) throws {
        if let array = try? [ProtocolEvent](from: decoder) {
            events = array
        } else {
            events = try Wrapper(from: decoder).events
        }
    }
}

struct LinkRPC: Sendable {
    let peerID: String
    let transport: any LinkTransport

    func call<Params: Encodable & Sendable, Result: Decodable>(
        _ method: LinkMethod, _ params: Params, timeout: TimeInterval = 30
    ) async throws -> Result {
        guard !peerID.isEmpty else { throw DaemonError.notConfigured }
        let line: Data
        do {
            line = try LinkFrames.line(method, params: params, expiresInSeconds: timeout)
        } catch {
            throw DaemonError.transport("The request could not be built: \(error)")
        }
        let answer: Data
        do {
            answer = try await transport.request(peerID: peerID, body: line, timeout: timeout)
        } catch is CancellationError {
            throw DaemonError.cancelled
        } catch let error as LinkTransportError {
            throw error.daemonError
        } catch {
            throw DaemonError.transport(error.localizedDescription)
        }
        let envelope: LinkEnvelope<Result>
        do {
            envelope = try JSONDecoder().decode(LinkEnvelope<Result>.self, from: answer)
        } catch {
            throw DaemonError.decoding(error.localizedDescription)
        }
        guard envelope.ok else {
            throw LinkRefusal(
                code: envelope.code ?? "failed", message: envelope.message ?? "", retryable: envelope.retryable ?? false
            ).daemonError
        }
        if let result = envelope.result { return result }
        if let empty = LinkEmptyResult() as? Result { return empty }
        if let blank = try? JSONDecoder().decode(Result.self, from: Data("{}".utf8)) { return blank }
        throw DaemonError.decoding("the computer answered without a result")
    }
}

private actor LinkCompatibilityGate {
    private var status: DaemonStatusReply?

    var verified: DaemonStatusReply? { status }

    func remember(_ reply: DaemonStatusReply) { status = reply }
}

public final class LinkSessionClient: DaemonClienting {
    private let config: DaemonConfig
    private let peerID: String
    private let transport: any LinkTransport
    private let gate = LinkCompatibilityGate()

    public convenience init(config: DaemonConfig) {
        self.init(config: config, transport: DeviceLink.transport)
    }

    public init(config: DaemonConfig, transport: any LinkTransport) {
        self.config = config
        self.peerID = config.linkPeerID ?? ""
        self.transport = transport
    }

    public func registerPushToken(_ token: String, environment: String, bundleID: String) async throws {
        try await callVoid(
            .pushRegister, LinkPushRegistration(token: token, environment: environment, bundleId: bundleID), timeout: 20
        )
    }

    public func sessionsNeedingYou(limit: Int = 20) async throws -> [String] {
        let sessions = try await listSessions()
        var waiting: [String] = []
        for session in sessions.prefix(limit) {
            try Task.checkCancellation()
            let pending: PendingReply = try await call(.sessionPending, LinkSessionQuery(sessionId: session.id), timeout: 20)
            if !pending.approvals.isEmpty || !pending.plans.isEmpty { waiting.append(session.id) }
        }
        return waiting
    }

    public func pathStates() -> AsyncStream<LinkPathState> {
        transport.pathState(peerID: peerID)
    }

    public func grantedScopes() async throws -> [LinkScope] {
        try await ensureCompatible().grantedScopes
    }

    public func health() async -> Bool {
        (try? await ensureCompatible()) != nil
    }

    @discardableResult
    private func ensureCompatible() async throws -> DaemonStatusReply {
        if let known = await gate.verified { return known }
        let reply: DaemonStatusReply = try await rawCall(.status, LinkEmptyParams(), timeout: 15)
        if let refusal = WireCompatibility.link.check(
            contractVersion: reply.contractVersion,
            protocolVersion: reply.protocolVersion,
            engineVersion: reply.version
        ) {
            throw DaemonError.transport(refusal.message)
        }
        await gate.remember(reply)
        return reply
    }

    private func notLiveKey(_ id: String) -> String { "\(config.base)#\(id)" }

    private func rawCall<Params: Encodable & Sendable, Result: Decodable>(
        _ method: LinkMethod, _ params: Params, timeout: TimeInterval = 30
    ) async throws -> Result {
        try await LinkRPC(peerID: peerID, transport: transport).call(method, params, timeout: timeout)
    }

    private func call<Params: Encodable & Sendable, Result: Decodable>(
        _ method: LinkMethod, _ params: Params, timeout: TimeInterval = 30
    ) async throws -> Result {
        try await ensureCompatible()
        return try await rawCall(method, params, timeout: timeout)
    }

    private func callVoid<Params: Encodable & Sendable>(
        _ method: LinkMethod, _ params: Params, timeout: TimeInterval = 30
    ) async throws {
        let _: LinkEmptyResult = try await call(method, params, timeout: timeout)
    }

    public func listSessions() async throws -> [SessionSummary] {
        try await call(.sessionList, LinkEmptyParams())
    }

    public func orchestrationSettings() async throws -> OrchestrationSettings {
        try await call(.orchestrationSettings, LinkEmptyParams())
    }

    public func eventHistory(session id: String) async throws -> [ProtocolEvent] {
        let result: LinkHistoryResult = try await call(.sessionHistory, LinkSessionQuery(sessionId: id))
        return result.events
    }

    public func events(session id: String, after seq: Int) -> AsyncThrowingStream<ProtocolEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task { [self] in
                do {
                    try await streamEvents(session: id, after: seq, into: continuation)
                    continuation.finish()
                } catch is CancellationError {
                    continuation.finish(throwing: DaemonError.cancelled)
                } catch let error as DaemonError {
                    continuation.finish(throwing: error)
                } catch let error as LinkTransportError {
                    continuation.finish(throwing: error.daemonError)
                } catch {
                    continuation.finish(throwing: DaemonError.transport(error.localizedDescription))
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func streamEvents(
        session id: String, after seq: Int, into continuation: AsyncThrowingStream<ProtocolEvent, Error>.Continuation
    ) async throws {
        if NotLiveRegistry.shared.contains(notLiveKey(id)) {
            throw DaemonError.transport(StreamBounds.notLiveText)
        }
        try await ensureCompatible()
        let cursor = StreamCursor(seq)
        while true {
            let flag = OneShotFlag()
            let clock = ProgressClock()
            clock.touch()
            do {
                try await StreamDeadline.run(boundSeconds: StreamBounds.deadAfterSeconds, clock: clock) { [self] in
                    try await pumpFrames(session: id, cursor: cursor, clock: clock, flag: flag, into: continuation)
                }
            } catch is StreamIdleError {
                throw DaemonError.transport(StreamBounds.deadStreamText)
            }
            guard flag.isRaised else { return }
            try await replay(session: id, cursor: cursor, into: continuation)
        }
    }

    private func pumpFrames(
        session id: String, cursor: StreamCursor, clock: ProgressClock, flag: OneShotFlag,
        into continuation: AsyncThrowingStream<ProtocolEvent, Error>.Continuation
    ) async throws {
        let frames = transport.stream(peerID: peerID) {
            let query = LinkSessionQuery(sessionId: id, after: cursor.current)
            return (try? LinkFrames.line(.sessionEvents, params: query, expiresInSeconds: 30)) ?? Data()
        }
        for try await frame in frames {
            clock.touch()
            if let refusal = LinkRefusal.fromFrame(frame) {
                if refusal.code == "session_not_live" { NotLiveRegistry.shared.insert(notLiveKey(id)) }
                throw refusal.daemonError
            }
            switch StreamFrameParser.parse(frame) {
            case .event(let event):
                cursor.advance(to: event.seq)
                continuation.yield(event)
            case .resync:
                flag.raise()
                return
            case .keepAlive, .malformed:
                continue
            }
        }
    }

    private func replay(
        session id: String, cursor: StreamCursor, into continuation: AsyncThrowingStream<ProtocolEvent, Error>.Continuation
    ) async throws {
        while true {
            let before = cursor.current
            let page: ReplayPage = try await call(
                .sessionReplay, LinkSessionQuery(sessionId: id, after: before, limit: StreamBounds.replayPageLimit)
            )
            for event in page.events {
                cursor.advance(to: event.seq)
                continuation.yield(event)
            }
            cursor.advance(to: page.next)
            if page.complete { return }
            if cursor.current <= before {
                throw DaemonError.decoding("the replay made no progress after sequence \(before)")
            }
        }
    }

    public func sendMessage(
        session id: String, text: String, nonce: String, workspaceRoot: String?
    ) async throws -> MessageDeliveryReceipt? {
        NotLiveRegistry.shared.remove(notLiveKey(id))
        let result: LinkSendResult = try await call(
            .sessionMessage, LinkSessionParams(sessionId: id, body: LinkMessageBody(text: text, nonce: nonce)), timeout: 90
        )
        return result.delivery
    }

    public func resolveToolApproval(
        session id: String, toolCallId: String, approved: Bool, execpolicyAmendment: [String]?
    ) async throws {
        let pending: PendingReply = try await call(.sessionPending, LinkSessionQuery(sessionId: id), timeout: 20)
        guard let card = pending.approvals.first(where: { $0.matches(toolCallId: toolCallId) }) else {
            throw ApprovalRefusal.notWaiting.daemonError
        }
        let amendment = approved ? execpolicyAmendment.flatMap { $0.isEmpty ? nil : $0 } : nil
        try await decide(
            session: id, card: card, approved: approved, toolCallId: toolCallId, planId: nil,
            amendment: amendment.map { ExecpolicyAmendmentBody(proposed: $0) }, method: .sessionApproveTool
        )
    }

    public func resolvePlan(session id: String, planId: String, approved: Bool) async throws {
        let pending: PendingReply = try await call(.sessionPending, LinkSessionQuery(sessionId: id), timeout: 20)
        guard let card = pending.plans.first(where: { $0.matches(planId: planId) }) else {
            throw ApprovalRefusal.notWaiting.daemonError
        }
        try await decide(
            session: id, card: card, approved: approved, toolCallId: nil, planId: planId,
            amendment: nil, method: .sessionResolvePlan
        )
    }

    private func decide(
        session id: String, card: PendingApprovalCard, approved: Bool, toolCallId: String?, planId: String?,
        amendment: ExecpolicyAmendmentBody?, method: LinkMethod
    ) async throws {
        let binding: ApprovalBinding
        do {
            binding = try card.binding(session: id)
        } catch let refusal as ApprovalRefusal {
            throw refusal.daemonError
        }
        var proof: ApprovalProof?
        if approved {
            do {
                guard let approvals = AgentClient.configuration.approvals else { throw ApprovalRefusal.notWaiting.daemonError }
                proof = try await approvals.sign(
                    binding: binding, display: card.shown, computerDevice: peerID, nowMs: LinkFrames.nowMs()
                )
            } catch let refusal as ApprovalRefusal {
                throw refusal.daemonError
            } catch let failure as ApprovalDeviceKey.Failure {
                throw DaemonError.transport(failure.errorDescription ?? "The approval could not be signed.")
            }
        }
        let body = ApprovalDecisionBody(
            toolCallId: toolCallId, planId: planId, approved: approved, binding: binding, proof: proof, decision: amendment
        )
        try await callVoid(method, LinkSessionParams(sessionId: id, body: body))
    }

    public func installSkill(
        slug: String, content: String, name: String?, description: String?, tags: [String]
    ) async throws {
        throw DaemonError.transport(AgentClient.configuration.text.linkInstallSkillUnsupported)
    }

    public func answerQuestion(session id: String, questionId: String, answers: [String]) async throws {
        let body = LinkAnswerBody(
            questionId: questionId,
            answers: Dictionary(uniqueKeysWithValues: answers.enumerated().map { (String($0.offset), $0.element) })
        )
        try await callVoid(.sessionAnswer, LinkSessionParams(sessionId: id, body: body))
    }

    public func interrupt(session id: String) async throws {
        try await callVoid(.sessionInterrupt, LinkSessionParams(sessionId: id, body: LinkEmptyParams()))
    }

    public func steer(session id: String, text: String) async throws {
        try await callVoid(.sessionSteer, LinkSessionParams(sessionId: id, body: LinkSteerBody(text: text)))
    }

    public func setModel(session id: String, model: String) async throws {
        try await callVoid(.sessionSetModel, LinkSessionParams(sessionId: id, body: LinkModelBody(model: model)))
    }

    public func createSession(title: String, workspaceRoot: String) async throws -> String {
        let created: LinkCreatedSession = try await call(
            .sessionCreate, LinkCreateBody(workspaceId: workspaceRoot, title: title)
        )
        return created.id
    }

    public func deleteSession(id: String) async throws {
        try await callVoid(.sessionDelete, LinkSessionParams(sessionId: id, body: LinkEmptyParams()))
    }
}

extension ApprovalRefusal {
    var daemonError: DaemonError {
        .transport(errorDescription ?? "Nothing was approved.")
    }
}
#endif
