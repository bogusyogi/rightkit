#if os(macOS)
import Foundation
import RightKitCredentials
import RightKitEngineClient
import RightKitSystem

/// What a host decides about the commands its ``HostCommandDesk`` brings. A result is `{"status": …}`, with
/// a `reason` when rejected.
@MainActor
public protocol HostCommandHandler: AnyObject {
    /// The command inside a signed envelope, or nil when the signature does not hold.
    func opened(_ envelope: [String: Any]) -> [String: Any]?
    func needsOwner(_ command: [String: Any]) -> Bool
    /// `verified` is true for an owner command that came signed.
    func apply(_ command: [String: Any], verified: Bool) -> [String: String]
    func sign(_ command: [String: Any]) async -> [String: String]
    /// Writes a protected setting the engine already had confirmed.
    func applyProtected(key: String, value: Any)
    func currentValue(of key: String) -> Any?
    /// The sentence the system prompt shows for a change that loosens a setting.
    func loosenReason(label: String, from: Any?, to: Any?) -> String
    func answered(_ command: [String: Any], _ result: [String: String])
    func republish(urgent: Bool)
}

/// Runs the commands other processes leave for the host: signed files in a folder, and changes and
/// commands held by the engine. Only signed ones may act as the owner, and an engine command that loosens
/// a setting waits for the owner's Touch ID or password.
@MainActor
public final class HostCommandDesk {
    private let queue: RightKitCommandFileQueue
    private let engine: HostEngineLink
    private let signCommand: String
    private let commandPrefix: String
    private weak var handler: (any HostCommandHandler)?
    private var taking = false
    private var takeAgain = false

    /// `signCommand` names the command answered by ``HostCommandHandler/sign(_:)``. An engine change whose
    /// key starts with `commandPrefix` is an owner command under the id that follows.
    public init(
        queue: RightKitCommandFileQueue, engine: HostEngineLink, signCommand: String, commandPrefix: String,
        handler: any HostCommandHandler
    ) {
        self.queue = queue
        self.engine = engine
        self.signCommand = signCommand
        self.commandPrefix = commandPrefix
        self.handler = handler
    }

    /// Runs every waiting file, then takes what the engine holds.
    public func drain() {
        guard let handler else { return }
        for file in queue.pending() {
            let result: [String: String]
            if let data = try? Data(contentsOf: file),
               let command = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                if let inner = handler.opened(command) {
                    if inner["command"] as? String == signCommand {
                        sign(inner, resultFile: file)
                        try? FileManager.default.removeItem(at: file)
                        continue
                    }
                    result = handler.apply(inner, verified: handler.needsOwner(inner))
                } else {
                    result = ["status": "rejected", "reason": "owner_channel_required"]
                }
                handler.answered(command, result)
            } else {
                result = ["status": "rejected", "reason": "unreadable"]
            }
            if queue.writeResult(for: file, result) { try? FileManager.default.removeItem(at: file) }
        }
        take()
        handler.republish(urgent: true)
    }

    /// Runs what the engine holds for this host. A call during a pass adds one more pass.
    public func take() {
        guard engine.isAvailable else { return }
        guard !taking else {
            takeAgain = true
            return
        }
        taking = true
        Task { [weak self, engine] in
            let changes = await Self.rows("changes", from: "remote.settings.take", engine)
            let commands = await Self.rows("commands", from: "notch.cmd.take", engine)
            guard let self else { return }
            for change in changes {
                if let key = change["key"] as? String, let value = change["value"] { self.change(key: key, value: value) }
            }
            for entry in commands { self.runEngineCommand(entry) }
            self.taking = false
            if self.takeAgain {
                self.takeAgain = false
                self.take()
            }
        }
    }

    private static func rows(_ name: String, from method: String, _ engine: HostEngineLink) async -> [[String: Any]] {
        await engine.reply(method)?[name] as? [[String: Any]] ?? []
    }

    private func change(key: String, value: Any) {
        guard key.hasPrefix(commandPrefix) else {
            handler?.applyProtected(key: key, value: value)
            return
        }
        runOwnerCommand(id: String(key.dropFirst(commandPrefix.count)), text: value as? String)
    }

    /// The id is the command's time in nanoseconds; it holds for a minute.
    private func runOwnerCommand(id: String, text: String?) {
        guard let handler, !id.isEmpty, id.count <= 32, id.allSatisfy(\.isASCII), id.allSatisfy(\.isNumber)
        else { return }
        let file = queue.directory.appendingPathComponent("\(id).json")
        let result: [String: String]
        if let stamp = Double(id), abs(Date().timeIntervalSince1970 - stamp / 1e9) <= 60,
           let data = text?.data(using: .utf8),
           let command = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           handler.needsOwner(command) {
            if command["command"] as? String == signCommand {
                sign(command, resultFile: file)
                return
            }
            result = handler.apply(command, verified: true)
        } else {
            result = ["status": "rejected", "reason": "expired_or_invalid"]
        }
        _ = queue.writeResult(for: file, result)
        handler.republish(urgent: true)
    }

    private func sign(_ command: [String: Any], resultFile: URL) {
        Task { [weak handler, queue] in
            guard let result = await handler?.sign(command) else { return }
            _ = queue.writeResult(for: resultFile, result)
        }
    }

    private func runEngineCommand(_ entry: [String: Any]) {
        guard let handler, let id = entry["id"] as? NSNumber, let command = entry["command"] as? [String: Any]
        else { return }
        let key = command["key"] as? String ?? ""
        let current = handler.currentValue(of: key)
        guard let rule = entry["guard"] as? [String: Any],
              RightKitSettingChange.loosens(
                wanted: command["value"], current: current, order: rule["order"] as? [Any] ?? [])
        else {
            answerEngine(id, command, handler.apply(command, verified: false))
            return
        }
        let reason = handler.loosenReason(
            label: rule["label"] as? String ?? key, from: current, to: command["value"])
        Task { [weak self] in
            let refusal = await Self.confirmOwner(reason: reason)
            guard let self, let handler = self.handler else { return }
            self.answerEngine(id, command, refusal.map { ["status": "rejected", "reason": $0] }
                ?? handler.apply(command, verified: false))
        }
    }

    private func answerEngine(_ id: NSNumber, _ command: [String: Any], _ result: [String: String]) {
        handler?.answered(command, result)
        handler?.republish(urgent: true)
        guard let params = try? JSONSerialization.data(withJSONObject: ["id": id, "result": result]) else { return }
        Task { [engine] in _ = try? await engine.call("notch.cmd.done", params: params) }
    }

    private static func confirmOwner(reason: String) async -> String? {
        switch await UserVerification.verify(reason: reason) {
        case .verified: return nil
        case .unavailable: return "owner_check_unavailable"
        case .cancelled, .failed: return "owner_check_declined"
        }
    }
}
#endif
