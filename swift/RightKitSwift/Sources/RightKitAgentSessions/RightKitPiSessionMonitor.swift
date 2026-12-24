#if os(macOS)
import Foundation
import RightKitWatch

/// One Pi session with a turn in flight.
public struct RightKitPiActivity: Sendable {
    public let id: String
    public let model: String
    public let since: Date

    public init(id: String, model: String, since: Date) {
        self.id = id
        self.model = model
        self.since = since
    }

    /// The turns in flight as busy sessions named after their model; none while watching is off.
    public static func sessions(_ activity: [RightKitPiActivity], detail: String,
                                watching: Bool = true) -> [RightKitAgentSession] {
        guard watching else { return [] }
        return activity.map {
            RightKitAgentSession(id: $0.id, name: $0.model, detail: detail, state: .busy,
                                 waitingFor: nil, since: $0.since)
        }
    }
}

/// Watches Pi's session files. Completed turns are reported once per provider after a short quiet
/// period; turns in flight are reported as they change.
@MainActor
public final class RightKitPiSessionMonitor {
    public static func defaultSessionsDirectory(home: String) -> URL {
        let environment = ProcessInfo.processInfo.environment
        let agentDirectory = environment["PI_CODING_AGENT_DIR"]
            .map { NSString(string: $0).expandingTildeInPath }
            ?? URL(fileURLWithPath: home).appendingPathComponent(".pi/agent").path
        return URL(fileURLWithPath: agentDirectory).appendingPathComponent("sessions")
    }

    private let directory: URL
    private let reader: RightKitPiSessionTailReader
    private let onResponse: (String) -> Void
    private let onActivity: (String, [RightKitPiActivity]) -> Void
    private var watcher: RightKitWatcher?
    private var consumer: Task<Void, Never>?
    private var pending: Set<String> = []
    private var debounce: DispatchWorkItem?
    private var active: [String: ActiveTurn] = [:]

    private struct ActiveTurn {
        let providerID: String
        let model: String
        let since: Date
    }

    public init(directory: URL,
                startedAt: Date = Date(),
                activityProviderID: @escaping (_ provider: String, _ model: String) -> String? = RightKitPiProviders.activityProviderID,
                usageProviderID: @escaping (_ provider: String) -> String? = RightKitPiProviders.usageProviderID,
                onResponse: @escaping (String) -> Void,
                onActivity: @escaping (String, [RightKitPiActivity]) -> Void = { _, _ in }) {
        self.directory = directory
        self.reader = RightKitPiSessionTailReader(
            startedAt: startedAt,
            activityProviderID: activityProviderID,
            usageProviderID: usageProviderID)
        self.onResponse = onResponse
        self.onActivity = onActivity
    }

    public func start() {
        stop()
        guard FileManager.default.fileExists(atPath: directory.path) else { return }

        guard let watcher = try? RightKitWatcher(RightKitWatchConfiguration(
            paths: [directory.path], sinceWhen: .sinceNow, latency: 0.2,
            watchRoot: false, noDefer: true
        )) else { return }
        self.watcher = watcher
        consumer = Task { @MainActor [weak self] in
            for await event in watcher.events {
                guard let self else { return }
                switch event {
                case .item(let path, _, _), .mustRescan(let path, _, _):
                    self.consume([path])
                case .historyDone, .rootChanged:
                    break
                }
            }
        }
    }

    public func stop() {
        debounce?.cancel()
        debounce = nil
        pending.removeAll()
        let providers = Set(active.values.map(\.providerID))
        active.removeAll()
        for provider in providers { onActivity(provider, []) }
        consumer?.cancel()
        consumer = nil
        watcher?.stop()
        watcher = nil
    }

    private func consume(_ paths: [String]) {
        var affected: Set<String> = []
        for path in paths where path.hasSuffix(".jsonl") {
            let result = reader.consume(URL(fileURLWithPath: path))
            pending.formUnion(result.completedUsageProviderIDs)
            for event in result.activityEvents {
                if let previous = active[event.sessionPath]?.providerID {
                    affected.insert(previous)
                }
                if event.isBusy {
                    active[event.sessionPath] = ActiveTurn(
                        providerID: event.providerID,
                        model: event.model,
                        since: event.timestamp
                    )
                    affected.insert(event.providerID)
                } else {
                    active.removeValue(forKey: event.sessionPath)
                    affected.insert(event.providerID)
                }
            }
        }
        for provider in affected {
            let sessions = active.compactMap { path, turn -> RightKitPiActivity? in
                guard turn.providerID == provider else { return nil }
                return RightKitPiActivity(id: "pi.\(path)", model: turn.model, since: turn.since)
            }
            onActivity(provider, sessions)
        }

        guard !pending.isEmpty else { return }
        debounce?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                let providers = self.pending
                self.pending.removeAll()
                for provider in providers.sorted() { self.onResponse(provider) }
            }
        }
        debounce = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.8, execute: work)
    }
}

/// The usage provider behind a provider and model as Pi names them.
public enum RightKitPiProviders {
    public static func usageProviderID(provider: String) -> String? {
        ["openai-codex": "codex", "xai": "grok"][provider]
    }

    public static func activityProviderID(provider: String, model: String) -> String? {
        let direct = [
            "anthropic": "claude",
            "deepseek": "deepseek",
            "github-copilot": "copilot",
            "google": "gemini-api",
            "google-gemini-cli": "gemini-api",
            "kimi-coding": "kimi",
            "minimax": "minimax",
            "moonshot": "kimi",
            "ollama": "ollama-local",
            "openai-codex": "codex",
            "xai": "grok",
            "z-ai": "glm",
            "zai": "glm",
        ]
        if let mapped = direct[provider] { return mapped }

        let name = model.lowercased()
        let families = [
            ("claude", "claude"),
            ("deepseek", "deepseek"),
            ("gemini", "gemini-api"),
            ("glm", "glm"),
            ("gpt", "codex"),
            ("grok", "grok"),
            ("kimi", "kimi"),
            ("minimax", "minimax"),
        ]
        return families.first { name.contains($0.0) }?.1
    }
}
#endif
