import Foundation
import os
import RightKitMeshClient
import RightKitPresentation

/// A file the owner attached. `temporary` marks a copy that is discarded once it has been sent.
public struct AgentAttachment: Identifiable, Sendable {
    public let id = String(UUID().uuidString.prefix(8))
    public let url: URL
    public let temporary: Bool
    public var name: String { url.lastPathComponent }

    public init(url: URL, temporary: Bool) {
        self.url = url
        self.temporary = temporary
    }
}

/// The paired computers and the calls the agent's tools make to them, supplied by the app.
public struct AgentComputerAccess: Sendable {
    public typealias SendFiles = @MainActor @Sendable (
        _ urls: [URL], _ computer: Computer, _ progress: @Sendable (Double) -> Void
    ) async throws -> SentFiles

    let peers: @MainActor @Sendable () -> [Peer]
    let status: @MainActor @Sendable (Peer) -> String
    let chats: @MainActor @Sendable (Peer) async throws -> [ChatSummary]
    let messages: @MainActor @Sendable (Peer, String, Int) async throws -> [ChatMessage]
    let send: @MainActor @Sendable (Peer, String, String) async throws -> SendReceipt
    let sendText: @MainActor @Sendable (String, Computer) async throws -> Void
    let sendFiles: SendFiles

    public init(
        peers: @escaping @MainActor @Sendable () -> [Peer],
        status: @escaping @MainActor @Sendable (Peer) -> String,
        chats: @escaping @MainActor @Sendable (_ peer: Peer) async throws -> [ChatSummary],
        messages: @escaping @MainActor @Sendable (_ peer: Peer, _ chat: String, _ limit: Int) async throws -> [ChatMessage],
        send: @escaping @MainActor @Sendable (_ peer: Peer, _ chat: String, _ text: String) async throws -> SendReceipt,
        sendText: @escaping @MainActor @Sendable (_ text: String, _ computer: Computer) async throws -> Void,
        sendFiles: @escaping SendFiles
    ) {
        self.peers = peers
        self.status = status
        self.chats = chats
        self.messages = messages
        self.send = send
        self.sendText = sendText
        self.sendFiles = sendFiles
    }
}

/// The app's words for what the tools report, show and ask the owner to approve.
public struct AgentToolWording: Sendable {
    public var argumentsNotObject: String
    public var unknownTool: @Sendable (_ tool: String) -> String
    public var noPeers: String
    public var platformLabel: @Sendable (Platform) -> String
    public var harnessLabel: @Sendable (Harness) -> String
    public var receiptLabel: @Sendable (SendReceipt) -> String
    public var sentStatusNote: @Sendable (_ provider: String) -> String
    public var noChats: @Sendable (_ computer: String) -> String
    public var chatBusy: String
    public var untrustedTitles: @Sendable (_ computer: String) -> String
    public var sentTitlesNote: @Sendable (_ computer: String, _ provider: String) -> String
    public var couldNotListChats: @Sendable (_ error: String) -> String
    public var sayWhichChat: String
    public var noTurns: String
    public var ownerName: String
    public var agentName: String
    public var untrustedText: @Sendable (_ computer: String) -> String
    public var sentTurnsNote: @Sendable (_ count: Int, _ computer: String, _ provider: String) -> String
    public var couldNotReadChat: @Sendable (_ error: String) -> String
    public var couldNotCheckChat: @Sendable (_ error: String) -> String
    public var noSuchChat: @Sendable (_ computer: String) -> String
    public var sendChatVerb: String
    public var chatDestination: @Sendable (_ title: String) -> String
    public var didNotArrive: String
    public var mayHaveArrived: String
    public var heldForOwner: String
    public var sentWithReceipt: @Sendable (_ receipt: String) -> String
    public var receiptDestination: @Sendable (_ computer: String, _ title: String) -> String
    public var sendFailed: @Sendable (_ error: String) -> String
    public var pasteVerb: String
    public var pasteDesktopDestination: String
    public var pasteServerDestination: String
    public var pasted: @Sendable (_ computer: String) -> String
    public var sentTo: @Sendable (_ computer: String) -> String
    public var pasteFailed: @Sendable (_ error: String) -> String
    public var useAttachedIDs: String
    public var couldNotReadFiles: @Sendable (_ error: String) -> String
    public var nothingInFiles: String
    public var fileCount: @Sendable (_ count: Int) -> String
    public var fileLine: @Sendable (_ path: String, _ size: String) -> String
    public var sendFilesVerb: String
    public var filesDestination: @Sendable (_ count: String, _ size: String) -> String
    public var copiesRemoved: String
    public var filesSent: @Sendable (_ count: String, _ computer: String) -> String
    public var sentState: String
    public var sendProblem: @Sendable (_ error: any Error, _ computer: String) -> String
    public var nothingSent: @Sendable (_ reason: String) -> String
    public var partlySent: @Sendable (_ reason: String, _ computer: String) -> String
    public var emptyConversation: String
    public var queueFull: String
    public var queued: String
    public var noComputer: String
    public var badText: @Sendable (_ limit: Int) -> String
    public var blockedChat: String
    public var declined: String
    public var sharingOff: String

    public init(
        argumentsNotObject: String,
        unknownTool: @escaping @Sendable (String) -> String,
        noPeers: String,
        platformLabel: @escaping @Sendable (Platform) -> String,
        harnessLabel: @escaping @Sendable (Harness) -> String,
        receiptLabel: @escaping @Sendable (SendReceipt) -> String,
        sentStatusNote: @escaping @Sendable (String) -> String,
        noChats: @escaping @Sendable (String) -> String,
        chatBusy: String,
        untrustedTitles: @escaping @Sendable (String) -> String,
        sentTitlesNote: @escaping @Sendable (String, String) -> String,
        couldNotListChats: @escaping @Sendable (String) -> String,
        sayWhichChat: String,
        noTurns: String,
        ownerName: String,
        agentName: String,
        untrustedText: @escaping @Sendable (String) -> String,
        sentTurnsNote: @escaping @Sendable (Int, String, String) -> String,
        couldNotReadChat: @escaping @Sendable (String) -> String,
        couldNotCheckChat: @escaping @Sendable (String) -> String,
        noSuchChat: @escaping @Sendable (String) -> String,
        sendChatVerb: String,
        chatDestination: @escaping @Sendable (String) -> String,
        didNotArrive: String,
        mayHaveArrived: String,
        heldForOwner: String,
        sentWithReceipt: @escaping @Sendable (String) -> String,
        receiptDestination: @escaping @Sendable (String, String) -> String,
        sendFailed: @escaping @Sendable (String) -> String,
        pasteVerb: String,
        pasteDesktopDestination: String,
        pasteServerDestination: String,
        pasted: @escaping @Sendable (String) -> String,
        sentTo: @escaping @Sendable (String) -> String,
        pasteFailed: @escaping @Sendable (String) -> String,
        useAttachedIDs: String,
        couldNotReadFiles: @escaping @Sendable (String) -> String,
        nothingInFiles: String,
        fileCount: @escaping @Sendable (Int) -> String,
        fileLine: @escaping @Sendable (String, String) -> String,
        sendFilesVerb: String,
        filesDestination: @escaping @Sendable (String, String) -> String,
        copiesRemoved: String,
        filesSent: @escaping @Sendable (String, String) -> String,
        sentState: String,
        sendProblem: @escaping @Sendable (any Error, String) -> String,
        nothingSent: @escaping @Sendable (String) -> String,
        partlySent: @escaping @Sendable (String, String) -> String,
        emptyConversation: String,
        queueFull: String,
        queued: String,
        noComputer: String,
        badText: @escaping @Sendable (Int) -> String,
        blockedChat: String,
        declined: String,
        sharingOff: String
    ) {
        self.argumentsNotObject = argumentsNotObject
        self.unknownTool = unknownTool
        self.noPeers = noPeers
        self.platformLabel = platformLabel
        self.harnessLabel = harnessLabel
        self.receiptLabel = receiptLabel
        self.sentStatusNote = sentStatusNote
        self.noChats = noChats
        self.chatBusy = chatBusy
        self.untrustedTitles = untrustedTitles
        self.sentTitlesNote = sentTitlesNote
        self.couldNotListChats = couldNotListChats
        self.sayWhichChat = sayWhichChat
        self.noTurns = noTurns
        self.ownerName = ownerName
        self.agentName = agentName
        self.untrustedText = untrustedText
        self.sentTurnsNote = sentTurnsNote
        self.couldNotReadChat = couldNotReadChat
        self.couldNotCheckChat = couldNotCheckChat
        self.noSuchChat = noSuchChat
        self.sendChatVerb = sendChatVerb
        self.chatDestination = chatDestination
        self.didNotArrive = didNotArrive
        self.mayHaveArrived = mayHaveArrived
        self.heldForOwner = heldForOwner
        self.sentWithReceipt = sentWithReceipt
        self.receiptDestination = receiptDestination
        self.sendFailed = sendFailed
        self.pasteVerb = pasteVerb
        self.pasteDesktopDestination = pasteDesktopDestination
        self.pasteServerDestination = pasteServerDestination
        self.pasted = pasted
        self.sentTo = sentTo
        self.pasteFailed = pasteFailed
        self.useAttachedIDs = useAttachedIDs
        self.couldNotReadFiles = couldNotReadFiles
        self.nothingInFiles = nothingInFiles
        self.fileCount = fileCount
        self.fileLine = fileLine
        self.sendFilesVerb = sendFilesVerb
        self.filesDestination = filesDestination
        self.copiesRemoved = copiesRemoved
        self.filesSent = filesSent
        self.sentState = sentState
        self.sendProblem = sendProblem
        self.nothingSent = nothingSent
        self.partlySent = partlySent
        self.emptyConversation = emptyConversation
        self.queueFull = queueFull
        self.queued = queued
        self.noComputer = noComputer
        self.badText = badText
        self.blockedChat = blockedChat
        self.declined = declined
        self.sharingOff = sharingOff
    }
}

/// The app's words for what each tool does and for the arguments that need a note, as the model reads them.
public struct AgentToolDescriptions: Sendable {
    private let computersList: String
    private let chatList: String
    private let chatRead: String
    private let chatSend: String
    private let sendText: String
    private let sendFiles: String
    private let threadRead: String
    private let queueTask: String
    private let computerID: String
    private let chatID: String
    private let turnLimit: String
    private let fileIDs: String
    private let taskText: String

    public init(
        computersList: String, chatList: String, chatRead: String, chatSend: String,
        sendText: String, sendFiles: String, threadRead: String, queueTask: String,
        computerID: String, chatID: String, turnLimit: String, fileIDs: String,
        taskText: String
    ) {
        self.computersList = computersList
        self.chatList = chatList
        self.chatRead = chatRead
        self.chatSend = chatSend
        self.sendText = sendText
        self.sendFiles = sendFiles
        self.threadRead = threadRead
        self.queueTask = queueTask
        self.computerID = computerID
        self.chatID = chatID
        self.turnLimit = turnLimit
        self.fileIDs = fileIDs
        self.taskText = taskText
    }

    /// The names and arguments `AgentTools.run` reads.
    public var specs: [AgentToolSpec] {
        [
            AgentToolSpec(
                name: "computers_list",
                description: computersList,
                schemaJSON: #"{"type":"object","properties":{},"additionalProperties":false}"#
            ),
            AgentToolSpec(
                name: "chat_list",
                description: chatList,
                schemaJSON: #"{"type":"object","properties":{"computer":{"type":"string","description":\#(Self.quoted(computerID))}},"required":["computer"],"additionalProperties":false}"#
            ),
            AgentToolSpec(
                name: "chat_read",
                description: chatRead,
                schemaJSON: #"{"type":"object","properties":{"computer":{"type":"string"},"chat":{"type":"string","description":\#(Self.quoted(chatID))},"limit":{"type":"integer","description":\#(Self.quoted(turnLimit))}},"required":["computer","chat"],"additionalProperties":false}"#
            ),
            AgentToolSpec(
                name: "chat_send",
                description: chatSend,
                schemaJSON: #"{"type":"object","properties":{"computer":{"type":"string"},"chat":{"type":"string"},"text":{"type":"string"}},"required":["computer","chat","text"],"additionalProperties":false}"#
            ),
            AgentToolSpec(
                name: "send_text",
                description: sendText,
                schemaJSON: #"{"type":"object","properties":{"computer":{"type":"string"},"text":{"type":"string"}},"required":["computer","text"],"additionalProperties":false}"#
            ),
            AgentToolSpec(
                name: "send_files",
                description: sendFiles,
                schemaJSON: #"{"type":"object","properties":{"computer":{"type":"string"},"files":{"type":"array","items":{"type":"string"},"description":\#(Self.quoted(fileIDs))}},"required":["computer","files"],"additionalProperties":false}"#
            ),
            AgentToolSpec(
                name: "thread_read",
                description: threadRead,
                schemaJSON: #"{"type":"object","properties":{},"additionalProperties":false}"#
            ),
            AgentToolSpec(
                name: "queue_task",
                description: queueTask,
                schemaJSON: #"{"type":"object","properties":{"text":{"type":"string","description":\#(Self.quoted(taskText))},"act":{"type":"boolean"}},"required":["text","act"],"additionalProperties":false}"#
            ),
        ]
    }

    private static func quoted(_ text: String) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .withoutEscapingSlashes
        return (try? encoder.encode(text)).map { String(decoding: $0, as: UTF8.self) } ?? "\"\""
    }
}

struct AgentToolOutcome: Sendable {
    var text: String
    var note: String?
    var presentation: ResponseContent?
    var spent: [AgentAttachment] = []

    init(text: String, note: String? = nil, presentation: ResponseContent? = nil) {
        self.text = text
        self.note = note
        self.presentation = presentation
    }

    static func problem(_ text: String) -> AgentToolOutcome {
        AgentToolOutcome(text: text, presentation: .notice(DisplayNotice(tone: .problem, message: text)))
    }

    static func info(_ text: String) -> AgentToolOutcome {
        AgentToolOutcome(text: text, presentation: .notice(DisplayNotice(tone: .info, message: text)))
    }
}

@MainActor
struct AgentTools {
    let computers: AgentComputerAccess
    let gate: PendingApprovalGate
    let blocklist: AgentBlocklistRules
    let queue: QueuedAgentTaskStore
    let wording: AgentToolWording
    let shareChatText: Bool
    let providerLabel: String
    let files: [AgentAttachment]
    var thread: @MainActor () -> String = { "" }

    static let maxSendCharacters = 8_000

    func run(_ call: AgentToolCall) async -> AgentToolOutcome {
        guard let args = AgentJSON.object(call.argumentsJSON) as? [String: Any] else {
            return .problem(wording.argumentsNotObject)
        }
        switch call.name {
        case "computers_list": return listComputers()
        case "chat_list": return await listChats(args)
        case "chat_read": return await readChat(args)
        case "chat_send": return await sendChat(args)
        case "send_text": return await sendText(args)
        case "send_files": return await sendFiles(args)
        case "thread_read": return readThread()
        case "queue_task": return queueTask(args)
        default: return .problem(wording.unknownTool(call.name))
        }
    }

    private func listComputers() -> AgentToolOutcome {
        let peers = computers.peers()
        if peers.isEmpty { return .info(wording.noPeers) }
        let shown = peers.filter { !blocklist.blocksComputer(id: $0.id, name: $0.name) }
        let paths = shown.map { computers.status($0) }
        let lines = zip(shown, paths).map { peer, path in
            "id=\(peer.id) name=\(peer.name) type=\(wording.platformLabel(peer.platform)) status=\(path)"
        }
        let rows = zip(shown, paths).map { peer, path in
            DisplayRow(id: peer.id, title: peer.name, detail: wording.platformLabel(peer.platform), status: path)
        }
        return AgentToolOutcome(text: lines.joined(separator: "\n"),
                                note: wording.sentStatusNote(providerLabel),
                                presentation: rows.isEmpty ? nil : ResponseContent.rows(rows))
    }

    private func listChats(_ args: [String: Any]) async -> AgentToolOutcome {
        guard shareChatText else { return sharingOff }
        guard let peer = computer(args) else { return noComputer }
        do {
            let chats = try await computers.chats(peer).filter { !blocklist.blocksChat(title: $0.title) }
            if chats.isEmpty { return .info(wording.noChats(peer.name)) }
            let listed = chats.prefix(40)
            let lines = listed.map {
                "chat=\($0.id) title=\(Self.clip($0.title, 80)) kind=\(wording.harnessLabel($0.harness)) busy=\($0.busy)"
            }
            let rows = listed.map {
                DisplayRow(id: $0.id, title: Self.clip($0.title, 80), detail: wording.harnessLabel($0.harness),
                           status: $0.busy ? wording.chatBusy : nil)
            }
            return AgentToolOutcome(
                text: wording.untrustedTitles(peer.name) + "\n" + lines.joined(separator: "\n"),
                note: wording.sentTitlesNote(peer.name, providerLabel),
                presentation: .rows(rows)
            )
        } catch {
            return .problem(wording.couldNotListChats(error.localizedDescription))
        }
    }

    private func readChat(_ args: [String: Any]) async -> AgentToolOutcome {
        guard shareChatText else { return sharingOff }
        guard let peer = computer(args) else { return noComputer }
        guard let chat = args["chat"] as? String, !chat.isEmpty else { return .problem(wording.sayWhichChat) }
        if await chatBlocked(peer: peer, chat: chat) { return blockedChat }
        let limit = min(max(args["limit"] as? Int ?? 10, 1), 20)
        do {
            let turns = try await computers.messages(peer, chat, limit)
            if turns.isEmpty { return .info(wording.noTurns) }
            var body = ""
            var shown: [TextElement] = []
            for turn in turns {
                let clipped = Self.clip(turn.text, 1_000)
                body += (turn.fromMe ? "owner: " : "agent: ") + clipped + "\n"
                shown.append(.paragraph([InlineRun(turn.fromMe ? wording.ownerName : wording.agentName, strong: true),
                                         InlineRun("\n" + clipped)]))
                if body.count > 8_000 { break }
            }
            return AgentToolOutcome(
                text: wording.untrustedText(peer.name) + "\n" + body,
                note: wording.sentTurnsNote(turns.count, peer.name, providerLabel),
                presentation: .text(TextDocument(elements: shown, unformatted: false))
            )
        } catch {
            return .problem(wording.couldNotReadChat(error.localizedDescription))
        }
    }

    private func sendChat(_ args: [String: Any]) async -> AgentToolOutcome {
        guard let peer = computer(args) else { return noComputer }
        guard let chat = args["chat"] as? String, !chat.isEmpty else { return .problem(wording.sayWhichChat) }
        guard let text = Self.sendable(args["text"]) else { return badText }
        let chats: [ChatSummary]
        do { chats = try await computers.chats(peer) } catch {
            return .problem(wording.couldNotCheckChat(error.localizedDescription))
        }
        guard let target = chats.first(where: { $0.id == chat }) else {
            return .problem(wording.noSuchChat(peer.name))
        }
        if blocklist.blocksChat(title: target.title) { return blockedChat }
        let action = PendingApprovalGate.Action(
            id: UUID().uuidString, verb: wording.sendChatVerb, computerName: peer.name,
            destination: wording.chatDestination(target.title), payload: text, asked: .now
        )
        guard await gate.request(action) else { return declined }
        do {
            let receipt = try await computers.send(peer, target.id, action.payload)
            let detail: String? = switch receipt {
            case .refused, .unsupported: wording.didNotArrive
            case .unknown: wording.mayHaveArrived
            case .held: wording.heldForOwner
            default: nil
            }
            return AgentToolOutcome(
                text: wording.sentWithReceipt(receipt.rawValue),
                presentation: .receipt(DisplayReceipt(operation: action.verb,
                                                      destination: wording.receiptDestination(peer.name, target.title),
                                                      state: wording.receiptLabel(receipt), detail: detail))
            )
        } catch {
            return Self.uncertain(wording.sendFailed(error.localizedDescription))
        }
    }

    private func sendText(_ args: [String: Any]) async -> AgentToolOutcome {
        guard let peer = computer(args) else { return noComputer }
        guard let text = Self.sendable(args["text"]) else { return badText }
        let action = PendingApprovalGate.Action(
            id: UUID().uuidString, verb: wording.pasteVerb, computerName: peer.name,
            destination: peer.platform.hasDesktopSections ? wording.pasteDesktopDestination : wording.pasteServerDestination,
            payload: text, asked: .now
        )
        guard await gate.request(action) else { return declined }
        do {
            try await computers.sendText(action.payload, peer)
            return .info(peer.platform.hasDesktopSections ? wording.pasted(peer.name) : wording.sentTo(peer.name))
        } catch {
            return Self.uncertain(wording.pasteFailed(error.localizedDescription))
        }
    }

    private func sendFiles(_ args: [String: Any]) async -> AgentToolOutcome {
        guard let peer = computer(args) else { return noComputer }
        let wanted = Set(args["files"] as? [String] ?? [])
        let chosen = files.filter { wanted.contains($0.id) }
        guard !chosen.isEmpty, chosen.count == wanted.count else {
            return .problem(wording.useAttachedIDs)
        }
        let urls = chosen.map(\.url)
        let entries: [MeshChatClient.Entry]
        do {
            let scoped = urls.filter { $0.startAccessingSecurityScopedResource() }
            defer { for url in scoped { url.stopAccessingSecurityScopedResource() } }
            entries = try MeshChatClient.collect(urls)
        } catch {
            return .problem(wording.couldNotReadFiles(error.localizedDescription))
        }
        guard !entries.isEmpty else { return .problem(wording.nothingInFiles) }
        let total = entries.reduce(UInt64(0)) { $0 + $1.size }
        let count = wording.fileCount(entries.count)
        let listed = entries.map { wording.fileLine($0.relPath, Int64($0.size).formatted(.byteCount(style: .file))) }
        let action = PendingApprovalGate.Action(
            id: UUID().uuidString, verb: wording.sendFilesVerb, computerName: peer.name,
            destination: wording.filesDestination(count, Int64(total).formatted(.byteCount(style: .file))),
            payload: listed.joined(separator: "\n"), asked: .now
        )
        guard await gate.request(action) else { return declined }
        let moving = OSAllocatedUnfairLock(initialState: false)
        do {
            let sent = try await computers.sendFiles(urls, peer, { _ in moving.withLock { $0 = true } })
            let copies = chosen.filter(\.temporary)
            let removal = copies.isEmpty ? "" : wording.copiesRemoved
            var outcome = AgentToolOutcome(
                text: wording.filesSent(count, peer.name) + removal,
                presentation: .receipt(DisplayReceipt(operation: action.verb, destination: peer.name,
                                                      state: wording.sentState, detail: sent.folder ?? sent.sample.first))
            )
            outcome.spent = copies
            return outcome
        } catch {
            let reason = wording.sendProblem(error, peer.name)
            guard moving.withLock({ $0 }) else { return .problem(wording.nothingSent(reason)) }
            return Self.uncertain(wording.partlySent(reason, peer.name))
        }
    }

    private func readThread() -> AgentToolOutcome {
        let text = thread()
        return text.isEmpty ? .info(wording.emptyConversation) : AgentToolOutcome(text: text)
    }

    private func queueTask(_ args: [String: Any]) -> AgentToolOutcome {
        guard let text = Self.sendable(args["text"]) else { return badText }
        let acting = args["act"] as? Bool ?? true
        guard queue.add(text: text, acting: acting) else {
            return .problem(wording.queueFull)
        }
        return .info(wording.queued)
    }

    private func chatBlocked(peer: Computer, chat: String) async -> Bool {
        guard let chats = try? await computers.chats(peer),
              let target = chats.first(where: { $0.id == chat }) else { return true }
        return blocklist.blocksChat(title: target.title)
    }

    private func computer(_ args: [String: Any]) -> Computer? {
        guard let key = args["computer"] as? String, !key.isEmpty else { return nil }
        let peers = computers.peers()
        let found = peers.first { $0.id == key }
            ?? peers.first { $0.name.caseInsensitiveCompare(key) == .orderedSame }
        guard let found, !blocklist.blocksComputer(id: found.id, name: found.name) else { return nil }
        return found
    }

    private static func uncertain(_ text: String) -> AgentToolOutcome {
        AgentToolOutcome(text: text, presentation: .notice(DisplayNotice(tone: .warning, message: text)))
    }

    private static func sendable(_ value: Any?) -> String? {
        guard let text = value as? String,
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              text.count <= maxSendCharacters else { return nil }
        return text
    }

    private static func clip(_ text: String, _ limit: Int) -> String {
        text.count > limit ? String(text.prefix(limit)) + "…" : text
    }

    private var noComputer: AgentToolOutcome { .problem(wording.noComputer) }
    private var badText: AgentToolOutcome { .problem(wording.badText(Self.maxSendCharacters)) }
    private var blockedChat: AgentToolOutcome { .problem(wording.blockedChat) }
    private var declined: AgentToolOutcome { .info(wording.declined) }
    private var sharingOff: AgentToolOutcome { .problem(wording.sharingOff) }
}
