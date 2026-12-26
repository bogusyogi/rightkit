#if !os(watchOS)
import Foundation
import RightKitDaemonClient

private struct SendMessageResponse: Decodable {
    let delivery: MessageDeliveryReceipt?
}

private struct ExecpolicyDecisionBody: Encodable {
    enum Outer: String, CodingKey { case approved = "approved_execpolicy_amendment" }
    enum Inner: String, CodingKey { case proposed = "proposed_execpolicy_amendment" }
    let proposed: [String]

    func encode(to encoder: Encoder) throws {
        var outer = encoder.container(keyedBy: Outer.self)
        var inner = outer.nestedContainer(keyedBy: Inner.self, forKey: .approved)
        try inner.encode(proposed, forKey: .proposed)
    }
}

private struct HealthBody: Decodable {
    let version: String?
    let contractVersion: Int?
    let protocolVersion: Int?
}

private actor CompatibilityGate {
    private var verified = false

    var isVerified: Bool { verified }

    func markVerified() { verified = true }
}

public final class DaemonClient: DaemonClienting {
    private let config: DaemonConfig
    private let session: URLSession
    private let gate = CompatibilityGate()

    public init(config: DaemonConfig) {
        self.config = config
        let configuration = URLSessionConfiguration.default
        configuration.timeoutIntervalForRequest = 30
        configuration.timeoutIntervalForResource = 3600
        self.session = URLSession(configuration: configuration)
    }

    public static func bootstrap() {
        DaemonClientFactory.make = { config in
            if config.targetKind == .computer { return LinkSessionClient(config: config) }
            return DaemonClient(config: config)
        }
    }

    public func health() async -> Bool {
        do {
            try await ensureCompatible()
            _ = try await send(path: "/health", method: "GET")
            return true
        } catch {
            return false
        }
    }

    private func ensureCompatible() async throws {
        guard AgentClient.configuration.wireRevision2 else { return }
        if await gate.isVerified { return }
        let data = try await send(path: "/health", method: "GET")
        let health = try? JSONDecoder().decode(HealthBody.self, from: data)
        if let refusal = WireCompatibility.http.check(
            contractVersion: health?.contractVersion,
            protocolVersion: health?.protocolVersion,
            engineVersion: health?.version
        ) {
            throw DaemonError.transport(refusal.message)
        }
        await gate.markVerified()
    }

    private func notLiveKey(_ id: String) -> String { "\(config.base)#\(id)" }

    public func listSessions() async throws -> [SessionSummary] {
        try await performDecoded([SessionSummary].self, path: "/sessions", method: "GET")
    }

    public func orchestrationSettings() async throws -> OrchestrationSettings {
        try await performDecoded(OrchestrationSettings.self, path: "/settings/orchestration", method: "GET")
    }

    public func eventHistory(session id: String) async throws -> [ProtocolEvent] {
        let data = try await perform(path: "/sessions/\(encodedSessionId(id))/events/history", method: "GET")
        if let events = try? JSONDecoder().decode([ProtocolEvent].self, from: data) {
            return events
        }
        struct Wrapper: Decodable { let events: [ProtocolEvent] }
        if let wrapper = try? JSONDecoder().decode(Wrapper.self, from: data) {
            return wrapper.events
        }
        throw DaemonError.decoding("unexpected /events/history response shape")
    }

    public func events(session id: String, after seq: Int) -> AsyncThrowingStream<ProtocolEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task { [self] in
                do {
                    if AgentClient.configuration.wireRevision2 {
                        try await streamRevision2(session: id, after: seq, into: continuation)
                    } else {
                        let bytes = try await openEventStream(session: id, after: seq)
                        try await pump(bytes, into: continuation)
                    }
                    continuation.finish()
                } catch is CancellationError {
                    continuation.finish(throwing: DaemonError.cancelled)
                } catch let error as DaemonError {
                    continuation.finish(throwing: error)
                } catch {
                    continuation.finish(throwing: DaemonError.transport(error.localizedDescription))
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func streamRevision2(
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
                    try await pumpRevision2(session: id, cursor: cursor, clock: clock, flag: flag, into: continuation)
                }
            } catch is StreamIdleError {
                throw DaemonError.transport(StreamBounds.deadStreamText)
            }
            guard flag.isRaised else { return }
            try await replay(session: id, cursor: cursor, into: continuation)
        }
    }

    private func pumpRevision2(
        session id: String, cursor: StreamCursor, clock: ProgressClock, flag: OneShotFlag,
        into continuation: AsyncThrowingStream<ProtocolEvent, Error>.Continuation
    ) async throws {
        let bytes = try await openEventStream(session: id, after: cursor.current)
        clock.touch()
        var parser = SSEParser()
        for try await byte in bytes {
            clock.touch()
            let frames: [SSEFrame]
            do {
                frames = try parser.feed(CollectionOfOne(byte))
            } catch SSEError.lineTooLong {
                throw DaemonError.transport(
                    "The daemon sent an event line larger than \(SSEParser.maxLineBytes) bytes."
                )
            }
            for frame in frames {
                guard !frame.data.isEmpty, let data = frame.data.data(using: .utf8) else { continue }
                switch StreamFrameParser.parse(data) {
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
    }

    private func replay(
        session id: String, cursor: StreamCursor, into continuation: AsyncThrowingStream<ProtocolEvent, Error>.Continuation
    ) async throws {
        while true {
            let before = cursor.current
            let path = "/sessions/\(encodedSessionId(id))/events/replay?after=\(before)&limit=\(StreamBounds.replayPageLimit)"
            let data = try await perform(path: path, method: "GET")
            let page: ReplayPage
            do {
                page = try JSONDecoder().decode(ReplayPage.self, from: data)
            } catch {
                throw DaemonError.decoding(error.localizedDescription)
            }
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

    private func openEventStream(session id: String, after seq: Int) async throws -> URLSession.AsyncBytes {
        let url = try eventsURL(session: id, after: seq)
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.setValue("Bearer \(config.token)", forHTTPHeaderField: "Authorization")
        request.timeoutInterval = 3600

        let (bytes, response) = try await session.bytes(for: request)
        if let http = response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) {
            var errorBody = Data()
            for try await byte in bytes {
                errorBody.append(byte)
                if errorBody.count >= 4096 { break }
            }
            if AgentClient.configuration.wireRevision2, http.statusCode == 404, NotLiveBody.matches(errorBody) {
                NotLiveRegistry.shared.insert(notLiveKey(id))
                throw DaemonError.transport(StreamBounds.notLiveText)
            }
            try validate(response: response, body: errorBody)
        }
        try validate(response: response)
        return bytes
    }

    private func pump(
        _ bytes: URLSession.AsyncBytes,
        into continuation: AsyncThrowingStream<ProtocolEvent, Error>.Continuation
    ) async throws {
        var parser = SSEParser()
        for try await byte in bytes {
            let frames: [SSEFrame]
            do {
                frames = try parser.feed(CollectionOfOne(byte))
            } catch SSEError.lineTooLong {
                throw DaemonError.transport(
                    "The daemon sent an event line larger than \(SSEParser.maxLineBytes) bytes."
                )
            }
            for frame in frames {
                guard !frame.data.isEmpty, let data = frame.data.data(using: .utf8) else { continue }
                if let event = try? JSONDecoder().decode(ProtocolEvent.self, from: data) {
                    continuation.yield(event)
                }
            }
        }
    }

    public func sendMessage(
        session id: String, text: String, nonce: String, workspaceRoot: String?
    ) async throws -> MessageDeliveryReceipt? {
        NotLiveRegistry.shared.remove(notLiveKey(id))
        let body = SessionMessageBody.build(text: text, nonce: nonce, workspaceRoot: workspaceRoot)
        let data = try await perform(
            path: "/sessions/\(encodedSessionId(id))/messages", method: "POST", body: encode(body)
        )
        return (try? JSONDecoder().decode(SendMessageResponse.self, from: data))?.delivery
    }

    public func resolveToolApproval(
        session id: String, toolCallId: String, approved: Bool, execpolicyAmendment: [String]?
    ) async throws {
        struct Body: Encodable { let toolCallId: String; let approved: Bool; let decision: ExecpolicyDecisionBody? }
        let amendment = approved ? execpolicyAmendment.flatMap { $0.isEmpty ? nil : $0 } : nil
        let body = Body(
            toolCallId: toolCallId, approved: approved, decision: amendment.map { ExecpolicyDecisionBody(proposed: $0) }
        )
        try await performVoid(path: "/sessions/\(encodedSessionId(id))/tool-approval", method: "POST", body: encode(body))
    }

    public func installSkill(
        slug: String, content: String, name: String?, description: String?, tags: [String]
    ) async throws {
        throw DaemonError.transport(AgentClient.configuration.text.installSkillUnsupported)
    }

    public func answerQuestion(session id: String, questionId: String, answers: [String]) async throws {
        struct Body: Encodable { let questionId: String; let answers: [String: String] }
        let body = Body(
            questionId: questionId,
            answers: Dictionary(uniqueKeysWithValues: answers.enumerated().map { (String($0.offset), $0.element) })
        )
        try await performVoid(path: "/sessions/\(encodedSessionId(id))/answer-question", method: "POST", body: encode(body))
    }

    public func resolvePlan(session id: String, planId: String, approved: Bool) async throws {
        struct Body: Encodable { let planId: String; let approved: Bool }
        let body = Body(planId: planId, approved: approved)
        try await performVoid(path: "/sessions/\(encodedSessionId(id))/resolve-plan", method: "POST", body: encode(body))
    }

    public func interrupt(session id: String) async throws {
        try await performVoid(path: "/sessions/\(encodedSessionId(id))/interrupt", method: "POST")
    }

    public func steer(session id: String, text: String) async throws {
        struct Body: Encodable { let text: String }
        try await performVoid(path: "/sessions/\(encodedSessionId(id))/steer", method: "POST", body: encode(Body(text: text)))
    }

    public func setModel(session id: String, model: String) async throws {
        struct Body: Encodable { let model: String }
        try await performVoid(path: "/sessions/\(encodedSessionId(id))", method: "PATCH", body: encode(Body(model: model)))
    }

    public func createSession(title: String, workspaceRoot: String) async throws -> String {
        struct Body: Encodable { let workspaceRoot: String; let title: String }
        struct Created: Decodable { let id: String }
        let created = try await performDecoded(
            Created.self, path: "/sessions", method: "POST",
            body: encode(Body(workspaceRoot: workspaceRoot, title: title))
        )
        return created.id
    }

    public func deleteSession(id: String) async throws {
        try await performVoid(path: "/sessions/\(encodedSessionId(id))", method: "DELETE")
    }

    private func encode<T: Encodable>(_ value: T) throws -> Data {
        do {
            return try JSONEncoder().encode(value)
        } catch {
            throw DaemonError.transport("encode failed: \(error.localizedDescription)")
        }
    }

    private func encodedSessionId(_ id: String) -> String {
        id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? id
    }

    private func makeRequest(path: String, method: String, body: Data?) throws -> URLRequest {
        guard let url = URL(string: config.base + path) else {
            throw DaemonError.transport("invalid URL for path \(path)")
        }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.setValue("Bearer \(config.token)", forHTTPHeaderField: "Authorization")
        if let body {
            request.httpBody = body
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        }
        return request
    }

    private func eventsURL(session id: String, after seq: Int) throws -> URL {
        guard var components = URLComponents(string: config.base + "/sessions/\(encodedSessionId(id))/events") else {
            throw DaemonError.transport("invalid events URL")
        }
        components.queryItems = [URLQueryItem(name: "after", value: String(seq))]
        guard let url = components.url else {
            throw DaemonError.transport("invalid events URL")
        }
        return url
    }

    private func validate(response: URLResponse, body: Data? = nil) throws {
        guard let http = response as? HTTPURLResponse else {
            throw DaemonError.transport("non-HTTP response")
        }
        guard (200..<300).contains(http.statusCode) else {
            let text = body.flatMap { String(data: $0, encoding: .utf8) } ?? ""
            throw DaemonError.http(status: http.statusCode, body: text)
        }
    }

    @discardableResult
    private func perform(path: String, method: String, body: Data? = nil) async throws -> Data {
        if path != "/health" { try await ensureCompatible() }
        return try await send(path: path, method: method, body: body)
    }

    @discardableResult
    private func send(path: String, method: String, body: Data? = nil) async throws -> Data {
        let request = try makeRequest(path: path, method: method, body: body)
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch let error as DaemonError {
            throw error
        } catch {
            throw DaemonError.transport(error.localizedDescription)
        }
        try validate(response: response, body: data)
        return data
    }

    private func performDecoded<T: Decodable>(_ type: T.Type, path: String, method: String, body: Data? = nil) async throws -> T {
        let data = try await perform(path: path, method: method, body: body)
        do {
            return try JSONDecoder().decode(T.self, from: data)
        } catch {
            throw DaemonError.decoding(error.localizedDescription)
        }
    }

    private func performVoid(path: String, method: String, body: Data? = nil) async throws {
        _ = try await perform(path: path, method: method, body: body)
    }
}
#endif
