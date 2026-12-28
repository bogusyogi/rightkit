import Foundation
import Observation
import RightKitEngineClient
import RightKitPresentation

public struct LinkedChatLink: Decodable, Sendable, Hashable {
    public let device: String
    public let ssh: String
    public let online: Bool
    public let lastOkMs: Double?
    public let lastErrorMs: Double?
    public let lastError: String?
}

public struct LinkedChatStatus: Decodable, Sendable {
    public let enabled: Bool
    public let hubRunning: Bool
    public let device: String
    public let chatsHere: Int
    public let links: [LinkedChatLink]
}

public struct LinkedChatPeer: Decodable, Sendable, Hashable {
    public let id: String
    public let name: String
    public let display: String
    public let device: String
    public let local: Bool
    public let kind: String
    public let state: String
    public let liveness: String
    public let updatedMs: Double?
    public let folder: String
    /// The Claude account's name when the computer has chats of more than one account, else empty or absent.
    public let account: String?
}

public struct LinkedChatReceipt: Decodable, Sendable {
    public let msgId: String
    public let chat: String
    public let state: String
    public let detail: String
}

/// How a delivery ended, as the engine names it.
public enum LinkedChatReceiptState: String, Sendable, CaseIterable {
    case delivered, sent, queued, held, refused, unsupported, unknown

    /// The other side has the text, so the typed draft is done with.
    public var tookIt: Bool {
        switch self {
        case .delivered, .sent, .queued, .held: true
        case .refused, .unsupported, .unknown: false
        }
    }
}

extension LinkedChatReceipt {
    /// Nil for a state this client does not know.
    public var outcome: LinkedChatReceiptState? { LinkedChatReceiptState(rawValue: state) }
}

public struct LinkedChatMessage: Decodable, Sendable, Hashable {
    public let id: String
    public let chat: String
    public let from: String
    public let body: String
    public let receivedMs: Double
}

public struct LinkedChatInbox: Decodable, Sendable {
    public let messages: [LinkedChatMessage]
    public let evicted: Int
}

public struct LinkedChatDeviceGroup: Sendable {
    public let device: String
    public let chats: [LinkedChatPeer]
}

private struct LinkedChatReply: Decodable, Sendable {
    let device: String
    let ssh: String
    let chats: Int
    let theirName: String?
}

private struct LinkedChatSendParams: Encodable, Sendable {
    let target: String
    let text: String
}

private struct LinkedChatUnlinkParams: Encodable, Sendable {
    let device: String
}

/// The words for the chat lines. The host owns every sentence; the rules here only choose one.
public struct LinkedChatWording: Sendable {
    public let secondsUnit: String
    public let minutesUnit: String
    public let hoursUnit: String
    public let daysUnit: String
    /// Shown before the first status reply.
    public let reading: String
    /// Shown when chat is turned off on this computer.
    public let off: String
    /// The status line: how many chats are on the named computer.
    public let chatsOn: @Sendable (Int, String) -> String
    /// Added after the status line when the host's hub is not reporting as running.
    public let hubNotRunning: String
    public let notSeen: String
    /// An age, worded as time past.
    public let ago: @Sendable (String) -> String
    /// Stands in for the age of a reachable computer with no last success time.
    public let justNow: String
    /// The line for a reachable computer, given its name and an age.
    public let reached: @Sendable (String, String) -> String
    /// The tail of an offline line, given the age of the last success.
    public let lastReached: @Sendable (String) -> String
    public let neverReached: String
    /// The line for an offline computer, given its name and the tail.
    public let offline: @Sendable (String, String) -> String
    /// The note after a computer is linked: its name, ssh host and chat count.
    public let linked: @Sendable (String, String, Int) -> String
    public let unlinked: @Sendable (String) -> String

    public init(
        secondsUnit: String,
        minutesUnit: String,
        hoursUnit: String,
        daysUnit: String,
        reading: String,
        off: String,
        chatsOn: @escaping @Sendable (Int, String) -> String,
        hubNotRunning: String,
        notSeen: String,
        ago: @escaping @Sendable (String) -> String,
        justNow: String,
        reached: @escaping @Sendable (String, String) -> String,
        lastReached: @escaping @Sendable (String) -> String,
        neverReached: String,
        offline: @escaping @Sendable (String, String) -> String,
        linked: @escaping @Sendable (String, String, Int) -> String,
        unlinked: @escaping @Sendable (String) -> String
    ) {
        self.secondsUnit = secondsUnit
        self.minutesUnit = minutesUnit
        self.hoursUnit = hoursUnit
        self.daysUnit = daysUnit
        self.reading = reading
        self.off = off
        self.chatsOn = chatsOn
        self.hubNotRunning = hubNotRunning
        self.notSeen = notSeen
        self.ago = ago
        self.justNow = justNow
        self.reached = reached
        self.lastReached = lastReached
        self.neverReached = neverReached
        self.offline = offline
        self.linked = linked
        self.unlinked = unlinked
    }
}

/// Ages and the chat status lines.
public struct LinkedChatFormat: Sendable {
    public let words: LinkedChatWording

    public init(words: LinkedChatWording) {
        self.words = words
    }

    public func age(_ ms: Double) -> String {
        RightKitCompactAge.text(ms: ms, seconds: words.secondsUnit, minutes: words.minutesUnit,
                                hours: words.hoursUnit, days: words.daysUnit)
    }

    public func lastSeen(_ ms: Double?) -> String {
        guard let ms, ms > 0 else { return words.notSeen }
        return words.ago(age(ms))
    }

    public func linkLine(_ link: LinkedChatLink) -> String {
        if link.online {
            let ago = link.lastOkMs.flatMap { $0 > 0 ? age($0) : nil } ?? words.justNow
            return words.reached(link.device, ago)
        }
        let since = link.lastOkMs.flatMap { $0 > 0 ? words.lastReached(age($0)) : nil } ?? words.neverReached
        return words.offline(link.device, since)
    }

    public func statusLine(_ status: LinkedChatStatus?) -> String {
        guard let status else { return words.reading }
        if !status.enabled { return words.off }
        var line = words.chatsOn(status.chatsHere, status.device)
        if !status.hubRunning { line += words.hubNotRunning }
        return line
    }

    public func meta(_ chat: LinkedChatPeer) -> String {
        var line = chat.state
        if let account = chat.account, !account.isEmpty { line = "\(account) · \(line)" }
        if chat.liveness != "unknown" { line += " · \(chat.liveness)" }
        return "\(line) · \(lastSeen(chat.updatedMs))"
    }
}

/// Chats on this computer and on linked computers: status, inbox, sending and linking.
@MainActor
@Observable
public final class LinkedChatModel {
    public static let liveSeconds = 3
    public static let peersSeconds = 30

    private let engine: any EngineClient
    private let wording: LinkedChatWording
    private let linkPathKey: String

    public private(set) var status: LinkedChatStatus?
    public private(set) var liveError: String?
    public private(set) var inbox: LinkedChatInbox?
    public var inboxOpen = false
    public private(set) var peers: [LinkedChatPeer]?
    public private(set) var peersError: String?
    public var query = ""
    public var selectedId: String?
    public var draft = ""
    public private(set) var sending = false
    public private(set) var receipt: LinkedChatReceipt?
    public private(set) var sendError: String?
    public var linkDevice = ""
    public var linkSsh = ""
    /// Where the program sits on the other computer; empty leaves it to the engine.
    public var linkPath = ""
    public private(set) var linking = false
    public private(set) var linkNote: String?
    public private(set) var linkError: String?
    public private(set) var unlinkTarget: String?
    public var confirmingUnlink = false

    private var peersBusy = false

    /// `linkPathKey` is the engine's name for `linkPath` in a `chat_link` request.
    public init(engine: any EngineClient, wording: LinkedChatWording, linkPathKey: String) {
        self.engine = engine
        self.wording = wording
        self.linkPathKey = linkPathKey
    }

    public var visiblePeers: [LinkedChatPeer] {
        let list = peers ?? []
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if q.isEmpty { return list }
        return list.filter {
            [$0.name, $0.device, $0.kind, $0.folder, $0.state].joined(separator: " ").lowercased().contains(q)
        }
    }

    public var chosen: LinkedChatPeer? {
        guard let selectedId else { return nil }
        return (peers ?? []).first { $0.id == selectedId }
    }

    public var canSend: Bool {
        chosen != nil && !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !sending
    }

    public var canLink: Bool {
        !linkDevice.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !linkSsh.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !linking
    }

    public var groups: [LinkedChatDeviceGroup] {
        var order: [String] = []
        var byDevice: [String: [LinkedChatPeer]] = [:]
        for chat in visiblePeers {
            if byDevice[chat.device] == nil { order.append(chat.device) }
            byDevice[chat.device, default: []].append(chat)
        }
        let local = order.filter { device in byDevice[device]?.contains { $0.local } ?? false }
        let linked = order.filter { !local.contains($0) }
        return (local + linked).map { LinkedChatDeviceGroup(device: $0, chats: byDevice[$0] ?? []) }
    }

    public func load() async {
        await refreshLive()
        await refreshPeers()
    }

    public func liveLoop(loadFirst: Bool) async {
        if loadFirst { await refreshLive() }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(Self.liveSeconds))
            if Task.isCancelled { break }
            await refreshLive()
        }
    }

    public func peersLoop(loadFirst: Bool) async {
        if loadFirst { await refreshPeers() }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(Self.peersSeconds))
            if Task.isCancelled { break }
            await refreshPeers()
        }
    }

    public func refreshLive() async {
        do {
            status = try await engine.call("chat_status", EngineEmpty(), as: LinkedChatStatus.self, timeout: .seconds(15))
            liveError = nil
        } catch is CancellationError {
            return
        } catch {
            liveError = EngineWire.describe(error)
        }
        do {
            inbox = try await engine.call("chat_inbox", EngineEmpty(), as: LinkedChatInbox.self, timeout: .seconds(15))
        } catch is CancellationError {
            return
        } catch {
            liveError = EngineWire.describe(error)
        }
    }

    public func refreshPeers() async {
        guard !peersBusy else { return }
        peersBusy = true
        defer { peersBusy = false }
        do {
            peers = try await engine.call("chat_peers", EngineEmpty(), as: [LinkedChatPeer].self, timeout: .seconds(90))
            peersError = nil
        } catch is CancellationError {
            return
        } catch {
            peersError = EngineWire.describe(error)
        }
    }

    public func send() {
        guard let chosen, canSend else { return }
        let text = draft
        let target = chosen.id
        sending = true
        sendError = nil
        Task {
            await self.deliver(target: target, text: text)
        }
    }

    private func deliver(target: String, text: String) async {
        defer { sending = false }
        do {
            let value = try await engine.call(
                "chat_send",
                LinkedChatSendParams(target: target, text: text),
                as: LinkedChatReceipt.self,
                timeout: .seconds(120)
            )
            receipt = value
            if value.outcome?.tookIt == true, draft == text { draft = "" }
        } catch {
            sendError = EngineWire.describe(error)
        }
    }

    public func link() {
        guard canLink else { return }
        var params = ["device": linkDevice, "sshHost": linkSsh]
        let path = linkPath.trimmingCharacters(in: .whitespacesAndNewlines)
        if !path.isEmpty { params[linkPathKey] = path }
        linking = true
        linkError = nil
        linkNote = nil
        Task {
            await self.performLink(params)
        }
    }

    private func performLink(_ params: [String: String]) async {
        defer { linking = false }
        do {
            let value = try await engine.call("chat_link", params, as: LinkedChatReply.self, timeout: .seconds(180))
            linkNote = wording.linked(value.device, value.ssh, value.chats)
            linkDevice = ""
            linkSsh = ""
            linkPath = ""
            await refreshLive()
            await refreshPeers()
        } catch {
            linkError = EngineWire.describe(error)
        }
    }

    public func askUnlink(_ device: String) {
        unlinkTarget = device
        confirmingUnlink = true
    }

    public func confirmUnlink() {
        guard let device = unlinkTarget else { return }
        linkError = nil
        linkNote = nil
        Task {
            await self.performUnlink(device)
        }
    }

    private func performUnlink(_ device: String) async {
        do {
            let body = try JSONEncoder().encode(LinkedChatUnlinkParams(device: device))
            _ = try await engine.call("chat_unlink", params: body, timeout: .seconds(30))
            linkNote = wording.unlinked(device)
            await refreshLive()
            await refreshPeers()
        } catch {
            linkError = EngineWire.describe(error)
        }
    }
}
