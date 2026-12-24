#if os(macOS)
import Foundation
import RightKitEngineClient
import RightKitSystem

/// Takes typing jobs a phone left with the engine, runs each through ``RightKitClaudeComposerDriver``
/// and reports how it ended, trying the report once more after half a second.
@MainActor
public final class RightKitTypingRelay {
    private let engine: HostEngineLink
    private let hostName: String
    private let enabled: @MainActor () -> Bool
    private let loop: RightKitPollLoop

    public init(
        engine: HostEngineLink, interval: TimeInterval, hostName: String, enabled: @escaping @MainActor () -> Bool
    ) {
        self.engine = engine
        self.hostName = hostName
        self.enabled = enabled
        loop = RightKitPollLoop(every: interval, tolerance: interval / 4, mode: .common)
    }

    /// Typing a phone's messages into a chat needs phones to be let into chats as well.
    public nonisolated static func isAllowed(phoneChats: Bool, typeIntoChat: Bool) -> Bool {
        phoneChats && typeIntoChat
    }

    public func start() {
        loop.start { [weak self] in self?.tick() }
    }

    public func stop() { loop.stop() }

    private func tick() {
        guard enabled(), engine.isAvailable else { return }
        loop.run { [weak self] in await self?.takeJob() }
    }

    private func takeJob() async {
        guard let request = await engine.reply("device.phone.typing.next")?["request"] as? [String: Any],
              let id = request["requestId"] as? String, !id.isEmpty
        else { return }
        let result: RightKitTypingResult
        if let job = RightKitTypingJob(request) {
            result = await RightKitClaudeComposerDriver.run(job, hostName: hostName)
        } else {
            result = .notUnderstood
        }
        let answer: [String: Any] = ["requestId": id, "state": result.state, "reason": result.reason]
        guard let body = try? JSONSerialization.data(withJSONObject: answer) else { return }
        for attempt in 0..<2 {
            if (try? await engine.call("device.phone.typing.done", params: body)) != nil { return }
            if attempt == 0 { try? await Task.sleep(nanoseconds: 500_000_000) }
        }
    }
}
#endif
