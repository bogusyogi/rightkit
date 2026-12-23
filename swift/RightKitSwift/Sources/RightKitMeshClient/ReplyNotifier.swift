import Foundation
import Observation
import UserNotifications

/// The host's notification ids and `userInfo` keys. The sender of a push and the notifications
/// already delivered use them, so a host keeps its values.
public struct ReplyNotificationKeys: Sendable {
    /// The `userInfo` key of a push that names what it opens.
    public let item: String
    /// The prefixes of that name, with their separators.
    public let approvalsPrefix: String
    public let chatPrefix: String
    public let answerPrefix: String
    public let actAnswerPrefix: String
    /// The start of a local reply notification's identifier.
    public let localIDPrefix: String
    /// The `userInfo` keys of a local reply notification.
    public let peer: String
    public let chat: String
    public let title: String

    public init(
        item: String, approvalsPrefix: String, chatPrefix: String, answerPrefix: String,
        actAnswerPrefix: String, localIDPrefix: String, peer: String, chat: String, title: String
    ) {
        self.item = item
        self.approvalsPrefix = approvalsPrefix
        self.chatPrefix = chatPrefix
        self.answerPrefix = answerPrefix
        self.actAnswerPrefix = actAnswerPrefix
        self.localIDPrefix = localIDPrefix
        self.peer = peer
        self.chat = chat
        self.title = title
    }
}

/// What a tapped push opens, read from its item name.
public enum PushRoute: Equatable, Sendable {
    case inbox(item: String)
    case answer(task: String)
    case actAnswer(task: String)
    case approvals
    case chat(peer: String, chat: String)

    public init?(userInfo: [AnyHashable: Any], keys: ReplyNotificationKeys) {
        guard let id = (userInfo[keys.item] as? String).flatMap(Self.plain) else { return nil }
        if id.hasPrefix(keys.approvalsPrefix) {
            self = .approvals
        } else if id.hasPrefix(keys.chatPrefix) {
            let parts = id.dropFirst(keys.chatPrefix.count).split(separator: ":", maxSplits: 1)
            guard parts.count == 2 else { return nil }
            self = .chat(peer: String(parts[0]), chat: String(parts[1]))
        } else if id.hasPrefix(keys.answerPrefix) {
            let task = String(id.dropFirst(keys.answerPrefix.count))
            guard !task.isEmpty else { return nil }
            self = .answer(task: task)
        } else if id.hasPrefix(keys.actAnswerPrefix) {
            let task = String(id.dropFirst(keys.actAnswerPrefix.count))
            guard !task.isEmpty else { return nil }
            self = .actAnswer(task: task)
        } else {
            self = .inbox(item: id)
        }
    }

    private static func plain(_ text: String) -> String? {
        let allowed = Set(".:_-")
        guard !text.isEmpty, text.count <= 128,
              text.allSatisfy({ ($0.isASCII && ($0.isLetter || $0.isNumber)) || allowed.contains($0) }) else { return nil }
        return text
    }
}

public struct ChatOpenRequest: Equatable, Sendable {
    public let peerID: String
    public let chatID: String
    public let title: String

    public init(peerID: String, chatID: String, title: String) {
        self.peerID = peerID
        self.chatID = chatID
        self.title = title
    }
}

/// Tells the owner when a chat they wrote to has a reply, once: by push or by local notification, never both.
/// The host makes itself the notification centre's delegate with this object.
@MainActor @Observable
public final class ReplyNotifier: NSObject, UNUserNotificationCenterDelegate {
    public var pendingOpen: ChatOpenRequest?
    public var pendingRoute: PushRoute?
    public private(set) var openThread: String?

    private struct Target {
        var title: String
        var sentAt: Date
        var seenKey: String?
        var notified = false
        var pushed = false
    }
    private var targets: [String: [String: Target]] = [:]
    private static let window: TimeInterval = 30 * 60
    private let askedKey: String
    private let keys: ReplyNotificationKeys
    private let enabled: @MainActor () -> Bool
    private let permissionAsked: @MainActor () async -> Void
    private let peerName: @MainActor (Peer) -> String

    /// `askedKey` is the defaults key that records permission was asked for. `keys` are the host's
    /// notification ids and `userInfo` keys. `enabled` is the host's switch.
    /// `permissionAsked` runs once, after the permission prompt is answered. `peerName` names a computer in a
    /// local notification.
    public init(
        askedKey: String, keys: ReplyNotificationKeys, enabled: @escaping @MainActor () -> Bool,
        permissionAsked: @escaping @MainActor () async -> Void,
        peerName: @escaping @MainActor (Peer) -> String
    ) {
        self.askedKey = askedKey
        self.keys = keys
        self.enabled = enabled
        self.permissionAsked = permissionAsked
        self.peerName = peerName
        super.init()
    }

    public static func key(_ message: ChatMessage) -> String {
        "\(Int(message.date.timeIntervalSince1970))|\(message.text.count)|\(message.text.prefix(40))"
    }

    public static func newestReplyKey(in turns: [ChatMessage]) -> String? {
        turns.last(where: { !$0.fromMe }).map(key)
    }

    public func threadOpened(peerID: String, chatID: String) { openThread = "\(peerID)/\(chatID)" }

    public func threadClosed(peerID: String, chatID: String) {
        if openThread == "\(peerID)/\(chatID)" { openThread = nil }
    }

    public func markSeen(peerID: String, chatID: String, key: String?) {
        targets[peerID]?[chatID]?.seenKey = key
        targets[peerID]?[chatID]?.pushed = false
    }

    public func recordSend(peer: Peer, chatID: String, title: String, baseline: String?) async {
        guard enabled() else { return }
        targets[peer.id, default: [:]][chatID] = Target(title: title, sentAt: .now, seenKey: baseline)
        guard !UserDefaults.standard.bool(forKey: askedKey) else { return }
        UserDefaults.standard.set(true, forKey: askedKey)
        let center = UNUserNotificationCenter.current()
        _ = try? await center.requestAuthorization(options: [.alert, .sound])
        await permissionAsked()
    }

    /// Looks for replies on each computer every 4 seconds until cancelled.
    public func watch(feeds: [ComputerFeed], client: any ComputerClient) async {
        var tasks: [Task<Void, Never>] = []
        for feed in feeds {
            tasks.append(Task {
                while !Task.isCancelled {
                    await self.poll(feed: feed, client: client)
                    try? await Task.sleep(for: .seconds(4))
                }
            })
        }
        await finishTogether(tasks)
    }

    public func poll(feed: ComputerFeed, client: any ComputerClient) async {
        guard enabled() else { return }
        let peer = feed.peer
        let cutoff = Date.now.addingTimeInterval(-Self.window)
        targets[peer.id] = targets[peer.id]?.filter { $0.value.sentAt >= cutoff }
        guard let mine = targets[peer.id], !mine.isEmpty else { return }
        for (chat, target) in mine {
            if openThread == "\(peer.id)/\(chat)" { continue }
            guard let turns = try? await client.messages(peer: peer, chat: chat, limit: 3),
                  let last = turns.last, !last.fromMe else { continue }
            let key = Self.key(last)
            guard key != targets[peer.id]?[chat]?.seenKey,
                  openThread != "\(peer.id)/\(chat)" else { continue }
            targets[peer.id]?[chat]?.seenKey = key
            if targets[peer.id]?[chat]?.pushed == true {
                targets[peer.id]?[chat]?.pushed = false
                continue
            }
            if await Self.pushWaits(.chat(peer: peer.id, chat: chat), since: target.sentAt, keys: keys) { continue }
            targets[peer.id]?[chat]?.notified = true
            let content = UNMutableNotificationContent()
            content.title = target.title
            content.subtitle = peerName(peer)
            content.body = String(Self.firstLine(last.text).prefix(140))
            content.sound = .default
            content.userInfo = [keys.peer: peer.id, keys.chat: chat, keys.title: target.title]
            let request = UNNotificationRequest(
                identifier: "\(keys.localIDPrefix)\(peer.id)-\(chat)", content: content, trigger: nil)
            try? await UNUserNotificationCenter.current().add(request)
        }
    }

    /// The first line with words in it, its runs of spaces made single.
    private static func firstLine(_ text: String) -> String {
        let line = text.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .first { !$0.isEmpty } ?? ""
        return line.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    private nonisolated static func pushWaits(_ route: PushRoute, since: Date, keys: ReplyNotificationKeys) async -> Bool {
        await UNUserNotificationCenter.current().deliveredNotifications().contains {
            $0.date >= since && PushRoute(userInfo: $0.request.content.userInfo, keys: keys) == route
        }
    }

    private func showsPush(peerID: String, chatID: String) -> Bool {
        if openThread == "\(peerID)/\(chatID)" { return false }
        guard let target = targets[peerID]?[chatID] else { return true }
        if target.notified { return false }
        targets[peerID]?[chatID]?.pushed = true
        return true
    }

    public nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse
    ) async {
        let info = response.notification.request.content.userInfo
        if let route = PushRoute(userInfo: info, keys: keys) {
            await MainActor.run { self.pendingRoute = route }
            return
        }
        guard let peer = info[keys.peer] as? String, let chat = info[keys.chat] as? String else { return }
        let title = info[keys.title] as? String ?? chat
        await MainActor.run {
            self.pendingOpen = ChatOpenRequest(peerID: peer, chatID: chat, title: title)
        }
    }

    public nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        guard case .chat(let peer, let chat)? = PushRoute(userInfo: notification.request.content.userInfo, keys: keys) else {
            return [.banner, .sound]
        }
        return await showsPush(peerID: peer, chatID: chat) ? [.banner, .sound] : []
    }
}
