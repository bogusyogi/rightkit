import Foundation

extension RightKitShareDevice {
    /// The route the engine named; nil when it named none.
    public var namedRoute: Route? {
        switch path {
        case "nearby": return .nearby
        case "direct": return .direct
        case "relay": return .relay
        default: return nil
        }
    }
}

/// One thing to say about the chats of linked devices. The host words each one.
public enum RightKitShareChatRow: Equatable, Sendable, Identifiable {
    case off
    case unreachable(device: String, sinceMs: Double?)
    case linked(device: String, chats: Int, okMs: Double?)
    /// The newest message was one sent from here, and it was refused or its fate is not known.
    case lastFailed(outcome: String, sentMs: Double)

    public var id: String {
        switch self {
        case .off: return "agents-off"
        case .unreachable(let device, _), .linked(let device, _, _): return "agent:" + device
        case .lastFailed: return RightKitShareCell.failedMessageRowID
        }
    }
}

extension RightKitShareChat {
    public var rows: [RightKitShareChatRow] {
        if enabled == false { return [.off] }
        var rows: [RightKitShareChatRow] = (links ?? []).map { link in
            link.error != nil
                ? .unreachable(device: link.device, sinceMs: link.lastErrorMs)
                : .linked(device: link.device, chats: link.chats ?? 0, okMs: link.lastOkMs)
        }
        if let activity, activity.sentMs > 0, activity.lastWasSent,
           let outcome = activity.lastOutcome, outcome == "refused" || outcome == "unknown" {
            rows.append(.lastFailed(outcome: outcome, sentMs: activity.sentMs))
        }
        return rows
    }
}

extension RightKitShareIncoming {
    /// Who sent this could not be confirmed.
    public var isUnverified: Bool { verified == false }

    /// The name of the folder an accept writes into: `unverified` for a sender that could not be
    /// confirmed, and nil for a message, which writes none.
    public func savedFolderName(saveFolder: String, unverified: String) -> String? {
        if isMessage { return nil }
        return isUnverified ? unverified : URL(fileURLWithPath: saveFolder).lastPathComponent
    }
}

#if os(macOS)
import AppKit

extension RightKitShareBox {
    public enum Availability: String, Sendable { case offline, disabled, `default`, ready }

    /// Where the box stands while the pasteboard holds something to send, or nothing.
    public func availability(clipboardReady: Bool) -> Availability {
        if !isOnline { return .offline }
        if !clipboardReady { return .disabled }
        return isDefault ? .default : .ready
    }

    public func takesPaste(clipboardReady: Bool) -> Bool { isReachable && clipboardReady }
}

/// What the gauge of a sharing cell lights up for.
public struct RightKitShareLight: Equatable, Sendable {
    public enum Subject: Equatable, Sendable {
        case flashed(String)
        case messageSent
        case messageReceived
    }

    public let subject: Subject
    public let at: Date
    /// The outcome of a sent message that is not settled yet.
    public let waitingFor: String?

    public init(subject: Subject, at: Date, waitingFor: String? = nil) {
        self.subject = subject
        self.at = at
        self.waitingFor = waitingFor
    }
}

extension RightKitShareRing {
    /// A flash comes first; then recent chat traffic, when the host shows it.
    public func light(_ activity: RightKitShareChatActivity?, showsChat: Bool) -> RightKitShareLight? {
        if let flash = flashing { return RightKitShareLight(subject: .flashed(flash.name), at: flash.at) }
        guard showsChat, let chat = chat(activity) else { return nil }
        switch chat {
        case .sent(let done, let outcome, let at):
            return RightKitShareLight(subject: .messageSent, at: at, waitingFor: done ? nil : outcome)
        case .received(let at):
            return RightKitShareLight(subject: .messageReceived, at: at)
        }
    }
}

extension RightKitShareSession {
    /// Where a paste goes: the chosen device, else the paste default, and whether it is the default.
    public func pasteTarget(_ chosen: RightKitShareDevice?) -> (device: RightKitShareDevice, isDefault: Bool)? {
        guard let device = chosen ?? pasteDefault else { return nil }
        return (device, chosen == nil || isPasteDefault(device))
    }

    /// The box with this id, when a press on it can send.
    public func reachableBox(_ id: String) -> RightKitShareBox? {
        boxes.first { $0.id == id && $0.isReachable }
    }

    /// Whether the paste chord is taken: a send target is hovered and sharing is up.
    public func capturesPaste(hovered: Bool) -> Bool {
        hovered && bridge.live?.running == true
    }
}

extension RightKitShareShelfEntry {
    /// When it arrived, nil for an entry kept without a time.
    public var receivedAt: Double? { at > 0 ? at : nil }
}

extension RightKitShareHistory {
    /// The received files that are still on disk, newest first.
    public var receivedFiles: [RightKitShareShelfEntry] {
        entries.filter { $0.text == nil && FileManager.default.fileExists(atPath: $0.path) }
    }
}
#endif
