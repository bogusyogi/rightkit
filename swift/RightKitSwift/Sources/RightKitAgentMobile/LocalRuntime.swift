#if !os(watchOS)
import Foundation
import RightKitCloudProviders

public struct LocalRuntimeProviderConfiguration: Encodable, Sendable {
    public var provider: String
    public var baseURL: String
    public var model: String
    public var apiKey: String
    public var reasoningEffort: String?

    enum CodingKeys: String, CodingKey {
        case provider = "protocol"
        case baseURL = "baseUrl"
        case model, apiKey, reasoningEffort
    }

    public init(
        provider: String,
        baseURL: String,
        model: String,
        apiKey: String,
        reasoningEffort: String? = nil
    ) {
        self.provider = provider
        self.baseURL = baseURL
        self.model = model
        self.apiKey = apiKey
        self.reasoningEffort = reasoningEffort
    }
}

public struct LocalTurnResult: Sendable {
    public let failure: String?
    public let undelivered: [String]
}

public actor LocalRuntime {
    public enum Failure: Error, LocalizedError {
        case start(String)
        case turn(String)
        case encoding(String)

        public var errorDescription: String? {
            switch self {
            case .start(let message): return "Could not start the local runtime: \(message)"
            case .turn(let message): return "The local agent turn failed: \(message)"
            case .encoding(let message): return "Local runtime encoding error: \(message)"
            }
        }
    }

    public struct Configuration: Encodable, Sendable {
        public var sessionId: String
        public var workspaceRoot: String
        public var mcpServers: [LocalRuntimeMCPConfiguration]
        public var provider: LocalRuntimeProviderConfiguration
        public var webSearch: LocalRuntimeWebSearchConfiguration?
        public var githubToken: String?
        public var cloudflare: LocalRuntimeCloudflareConfiguration?
        public var maxIterations: Int?
        public var permissionMode: String
        public var checkpointJson: String?
        public var bundledSkillsDir: String?
        public var budgetCeilingUsd: Double?
        public var workspaceTrust: String

        public init(
            sessionId: String,
            workspaceRoot: URL,
            provider: LocalRuntimeProviderConfiguration,
            mcpServers: [LocalRuntimeMCPConfiguration] = [],
            webSearch: LocalRuntimeWebSearchConfiguration? = nil,
            githubToken: String? = nil,
            cloudflare: LocalRuntimeCloudflareConfiguration? = nil,
            maxIterations: Int? = nil,
            permissionMode: String = AgentPermissionMode.standard.rawValue,
            checkpointJson: String? = nil,
            bundledSkillsDir: String? = nil,
            budgetCeilingUsd: Double? = nil,
            workspaceTrust: String = "untrusted"
        ) {
            self.sessionId = sessionId
            self.workspaceRoot = workspaceRoot.path
            self.provider = provider
            self.mcpServers = mcpServers
            self.webSearch = webSearch
            self.githubToken = githubToken
            self.cloudflare = cloudflare
            self.maxIterations = maxIterations
            self.permissionMode = permissionMode
            self.checkpointJson = checkpointJson
            self.bundledSkillsDir = bundledSkillsDir
            self.budgetCeilingUsd = budgetCeilingUsd
            self.workspaceTrust = workspaceTrust
        }
    }

    private final class Handle: @unchecked Sendable {
        let raw: OpaquePointer
        private let release: LocalAgentEngine.RuntimeFree
        init(_ raw: OpaquePointer, release: @escaping LocalAgentEngine.RuntimeFree) {
            self.raw = raw
            self.release = release
        }
        deinit { release(raw) }
    }

    private let engine: LocalAgentEngine
    private var live: Handle?
    private var turnEnd: LocalTurnEnd?

    public init(configuration: Configuration, engine: LocalAgentEngine) throws {
        self.engine = engine
        guard
            engine.installWasmExecutor(
                engine.wasmExecute,
                engine.wasmResponseFree
            ) == 0
        else {
            throw Failure.start("could not install WasmKit executor")
        }
        guard
            engine.installWebRenderer(
                engine.webRender,
                engine.webResponseFree
            ) == 0
        else {
            throw Failure.start("could not install WebKit renderer")
        }
        let payload: Data
        do {
            payload = try JSONEncoder().encode(configuration)
        } catch {
            throw Failure.encoding(error.localizedDescription)
        }
        guard let json = String(data: payload, encoding: .utf8) else {
            throw Failure.encoding("configuration was not valid UTF-8")
        }

        var errorPointer: UnsafeMutablePointer<CChar>?
        let created = json.withCString { engine.runtimeNew($0, &errorPointer) }

        guard let created else {
            let message = engine.takeString(errorPointer) ?? "unknown error"
            throw Failure.start(message)
        }
        self.live = Handle(created, release: engine.runtimeFree)
    }

    public func submit(_ text: String) async throws -> LocalTurnResult {
        guard let turnHandle = live else { throw Failure.turn("runtime has been shut down") }

        let end = LocalTurnEnd()
        turnEnd = end

        return await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async { [turnHandle, engine] in
                let status = text.withCString {
                    engine.runtimeSubmit(turnHandle.raw, $0)
                }
                end.finish()
                let failure: String? = status == 0
                    ? nil
                    : engine.takeString(
                        engine.runtimeLastError(turnHandle.raw)
                    ) ?? "unknown error"
                let undelivered = engine.takeString(
                    engine.runtimeTakeUndeliveredSteers(turnHandle.raw)
                ).flatMap { try? JSONDecoder().decode([String].self, from: Data($0.utf8)) }
                continuation.resume(
                    returning: LocalTurnResult(failure: failure, undelivered: undelivered ?? []))
            }
        }
    }

    public func deferredInboxBridge() -> LocalDeferredInboxBridge? {
        live.map { LocalDeferredInboxBridge(raw: $0.raw, engine: engine) }
    }

    public func drainEvents<Event: Decodable & Sendable>(as type: Event.Type) -> [Event] {
        guard let live else { return [] }
        guard
            let json = engine.takeString(
                engine.runtimeDrainEvents(live.raw)
            )
        else { return [] }
        guard let data = json.data(using: .utf8) else { return [] }
        return (try? JSONDecoder().decode([Event].self, from: data)) ?? []
    }

    public var cursor: Int64 {
        guard let live else { return -1 }
        return engine.runtimeCursor(live.raw)
    }

    public func setCursor(_ cursor: Int64) {
        guard let live else { return }
        engine.runtimeSetCursor(live.raw, cursor)
    }

    /// The engine answers only between turns, so the wait is off this actor: a stop or an approval must
    /// still reach the turn in flight.
    public func checkpoint() async -> String? {
        guard let handle = live else { return nil }
        return await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async { [handle, engine] in
                continuation.resume(returning: engine.takeString(engine.runtimeCheckpoint(handle.raw)))
            }
        }
    }

    public func sessionRecap() throws -> String? {
        guard let live else { throw Failure.turn("runtime has been shut down") }
        guard
            let json = engine.takeString(
                engine.runtimeSessionRecap(live.raw)
            )
        else {
            throw Failure.turn(
                engine.takeString(
                    engine.runtimeLastError(live.raw)
                ) ?? "could not generate session recap")
        }
        return try JSONDecoder().decode(String?.self, from: Data(json.utf8))
    }

    public func sessionBriefing() async throws -> LocalSessionBriefing? {
        guard let briefingHandle = live else { throw Failure.turn("runtime has been shut down") }
        let json: String? = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async { [briefingHandle, engine] in
                let raw = engine.runtimeSessionBriefing(briefingHandle.raw)
                defer { if let raw { engine.stringFree(raw) } }
                continuation.resume(returning: raw.map { String(cString: $0) })
            }
        }
        guard let json else {
            throw Failure.turn(
                engine.takeString(
                    engine.runtimeLastError(briefingHandle.raw)
                ) ?? "could not generate session briefing")
        }
        return try JSONDecoder().decode(LocalSessionBriefing?.self, from: Data(json.utf8))
    }

    public func createGoal(_ goal: String) throws -> LocalGoalStatus {
        guard let live else { throw Failure.turn("runtime has been shut down") }
        guard let raw = goal.withCString({ engine.runtimeGoalCreate(live.raw, $0) }) else {
            throw Failure.turn(
                engine.takeString(engine.runtimeLastError(live.raw))
                    ?? "could not create goal")
        }
        defer { engine.stringFree(raw) }
        return try JSONDecoder().decode(LocalGoalStatus.self, from: Data(String(cString: raw).utf8))
    }

    public func goalStatus() throws -> LocalGoalStatus? {
        guard let live else { throw Failure.turn("runtime has been shut down") }
        guard let raw = engine.runtimeGoalStatus(live.raw) else {
            throw Failure.turn(
                engine.takeString(engine.runtimeLastError(live.raw))
                    ?? "could not read goal status")
        }
        defer { engine.stringFree(raw) }
        return try JSONDecoder().decode(LocalGoalStatus?.self, from: Data(String(cString: raw).utf8))
    }

    public func auditGoal() async throws -> LocalGoalStatus {
        guard let auditHandle = live else { throw Failure.turn("runtime has been shut down") }
        let json: String? = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async { [auditHandle, engine] in
                let raw = engine.runtimeGoalAudit(auditHandle.raw)
                defer { if let raw { engine.stringFree(raw) } }
                continuation.resume(returning: raw.map { String(cString: $0) })
            }
        }
        guard let json else {
            throw Failure.turn(
                engine.takeString(engine.runtimeLastError(auditHandle.raw))
                    ?? "could not audit goal")
        }
        return try JSONDecoder().decode(LocalGoalStatus.self, from: Data(json.utf8))
    }

    public func stopGoal() throws -> LocalGoalStatus? {
        guard let live else { throw Failure.turn("runtime has been shut down") }
        guard let raw = engine.runtimeGoalStop(live.raw) else {
            throw Failure.turn(
                engine.takeString(engine.runtimeLastError(live.raw))
                    ?? "could not stop goal")
        }
        defer { engine.stringFree(raw) }
        return try JSONDecoder().decode(LocalGoalStatus?.self, from: Data(String(cString: raw).utf8))
    }
}

extension LocalRuntime {
    public func diffWalkthrough(_ diff: String) throws -> [LocalDiffWalkthroughHunk] {
        guard let live else { throw Failure.turn("runtime has been shut down") }
        let payload = try JSONEncoder().encode(DiffWalkthroughRequest(diff: diff))
        guard let json = String(data: payload, encoding: .utf8),
            let raw = json.withCString({ engine.runtimeDiffWalkthrough(live.raw, $0) })
        else {
            throw Failure.turn(
                engine.takeString(
                    engine.runtimeLastError(live.raw)
                ) ?? "could not generate diff walkthrough")
        }
        defer { engine.stringFree(raw) }
        return try JSONDecoder().decode(
            [DiffWalkthroughResponseHunk].self, from: Data(String(cString: raw).utf8)
        )
        .enumerated()
        .map { index, hunk in
            LocalDiffWalkthroughHunk(
                id: "walkthrough-\(index)-\(hunk.header)",
                header: hunk.header,
                diff: hunk.diff,
                narration: hunk.narration
            )
        }
    }

    public func toolNames() -> [String] {
        guard let live else { return [] }
        guard
            let json = engine.takeString(
                engine.runtimeToolNames(live.raw)
            )
        else { return [] }
        guard let data = json.data(using: .utf8) else { return [] }
        return (try? JSONDecoder().decode([String].self, from: data)) ?? []
    }

    @discardableResult
    public func resolveApproval(toolCallId: String, approved: Bool) -> Bool {
        guard let live else { return false }
        return toolCallId.withCString {
            engine.runtimeResolveApproval(live.raw, $0, approved)
        } == 1
    }

    @discardableResult
    public func resolveQuestion(questionId: String, answersJSON: String) -> Int32 {
        guard let live else { return 0 }
        return questionId.withCString { questionPtr in
            answersJSON.withCString { answersPtr in
                engine.runtimeResolveQuestion(live.raw, questionPtr, answersPtr)
            }
        }
    }

    @discardableResult
    public func resolvePlan(planId: String, approved: Bool) -> Bool {
        guard let live else { return false }
        return planId.withCString {
            engine.runtimeResolvePlan(live.raw, $0, approved)
        } == 1
    }

    public func pendingApprovals() -> [String] {
        guard let live else { return [] }
        guard
            let json = engine.takeString(
                engine.runtimePendingApprovals(live.raw)
            )
        else { return [] }
        guard let data = json.data(using: .utf8) else { return [] }
        return (try? JSONDecoder().decode([String].self, from: data)) ?? []
    }

    public func interrupt() {
        guard let live else { return }
        engine.runtimeInterrupt(live.raw)
    }

    public func steer(_ text: String) -> Bool {
        guard let live else { return false }
        return text.withCString {
            engine.runtimeSteer(live.raw, $0)
        } == 1
    }

    public func pendingCredentials() -> [LocalPendingCredential]? {
        guard let live,
            let json = engine.takeString(
                engine.runtimePendingCredentials(live.raw)
            )
        else { return nil }
        return try? JSONDecoder().decode([LocalPendingCredential].self, from: Data(json.utf8))
    }

    public func resolveCredential(toolCallId: String, value: String?) -> Int32 {
        guard let live else { return 0 }
        return toolCallId.withCString { idPointer in
            guard let value else {
                return engine.runtimeResolveCredential(live.raw, idPointer, nil)
            }
            return value.withCString {
                engine.runtimeResolveCredential(live.raw, idPointer, $0)
            }
        }
    }

    public func updateCloudflareCredential(_ configuration: LocalRuntimeCloudflareConfiguration) {
        guard let live else { return }
        guard let payload = try? JSONEncoder().encode(configuration),
            let json = String(data: payload, encoding: .utf8)
        else { return }
        _ = json.withCString { cString in
            engine.runtimeUpdateCloudflareCredential(live.raw, cString)
        }
    }

    /// Stops the turn in flight for good. The engine lowers its interrupt flag as a turn starts, so a
    /// stop that arrives first is lost: it is repeated until the turn has returned.
    public func halt() {
        interrupt()
        guard let handle = live, let end = turnEnd, !end.isFinished else { return }
        Task.detached { [engine] in
            await end.repeatUntilFinished { engine.runtimeInterrupt(handle.raw) }
        }
    }

    public func shutDown() {
        halt()
        live = nil
    }
}

/// Set once a submitted turn has returned, from whichever thread ran it.
final class LocalTurnEnd: @unchecked Sendable {
    private let lock = NSLock()
    private var finished = false

    var isFinished: Bool { lock.withLock { finished } }

    func finish() { lock.withLock { finished = true } }

    func repeatUntilFinished(_ stop: @Sendable () -> Void) async {
        var pause = Duration.milliseconds(5)
        while !isFinished {
            try? await Task.sleep(for: pause)
            if !isFinished { stop() }
            pause = min(pause * 2, .milliseconds(100))
        }
    }
}

private struct DiffWalkthroughRequest: Encodable {
    let diff: String
}

private struct DiffWalkthroughResponseHunk: Decodable {
    let header: String
    let diff: String
    let narration: String?
}

public struct LocalDiffWalkthroughHunk: Identifiable, Equatable, Sendable {
    public let id: String
    public let header: String
    public let diff: String
    /// Nil when the reply left this hunk without text.
    public let narration: String?

    public init(id: String, header: String, diff: String, narration: String?) {
        self.id = id
        self.header = header
        self.diff = diff
        self.narration = narration.flatMap {
            $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : $0
        }
    }
}

public struct LocalPendingCredential: Decodable, Sendable {
    public let toolCallId: String
    public let provider: String
    public let reason: String
}
#endif
