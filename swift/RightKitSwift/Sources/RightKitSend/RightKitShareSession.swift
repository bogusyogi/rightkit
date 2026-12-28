#if os(macOS)
import AppKit

/// The one card a share session has up.
public enum RightKitShareCard: Equatable, Sendable {
    case none
    case incoming(String)
    case saved([String])
    case message(String)
    case note
    case choose
    case sending
}

/// What the user pressed on a share card. On an incoming request only the two accepts accept.
public enum RightKitShareChoice: Equatable, Sendable {
    case accept
    case acceptAlways
    case showFiles
    case copyText
    case openLink
    case sendTo(String)
    case refresh
    case cancel
    case action
    /// Anything else; it cancels nothing and accepts nothing.
    case dismiss
}

/// What a finished transfer asks the host to say and keep.
public enum RightKitShareOutcome: Equatable, Sendable {
    case clipboardText(String)
    case clipboardFiles([String])
    case message(String)
    case files([String])
    case sent(count: Int)
    case declined
    case failed(retry: Bool)

    public init?(_ transfer: RightKitShareTransfer) {
        switch (transfer.direction, transfer.state) {
        case ("receive", "done") where transfer.message != nil && transfer.clipboard == true:
            self = .clipboardText(transfer.message ?? "")
        case ("receive", "done") where transfer.clipboard == true:
            self = .clipboardFiles(transfer.savedFiles ?? [])
        case ("receive", "done") where transfer.message != nil:
            self = .message(transfer.message ?? "")
        case ("receive", "done"):
            self = .files(transfer.savedFiles ?? [])
        case ("send", "done"):
            self = .sent(count: max(transfer.filesTotal, 1))
        case (_, "declined"):
            self = .declined
        case (_, "failed"):
            self = .failed(retry: transfer.direction == "send" && transfer.retryable == true)
        default:
            return nil
        }
    }
}

extension RightKitShareTransfer {
    /// Done over total, 0 to 1.
    public var fraction: Double {
        totalBytes > 0 ? min(max(Double(doneBytes) / Double(totalBytes), 0), 1) : 0
    }

    /// Which file of how many is under way; nil for a transfer of one.
    public var fileStep: (current: Int, total: Int)? {
        filesTotal > 1 ? (min(filesDone + 1, filesTotal), filesTotal) : nil
    }
}

/// Where a send stands, as its card shows it.
public enum RightKitShareSendStage: Equatable, Sendable {
    /// Not accepted yet; it can be cancelled once the transfer exists.
    case waiting(canCancel: Bool)
    case active
    case done(count: Int)
    /// Kept for a device that is away.
    case queued
    case declined
    case failed(canRetry: Bool)

    public init(_ transfer: RightKitShareTransfer?) {
        guard let transfer else { self = .waiting(canCancel: false); return }
        switch transfer.state {
        case "active": self = .active
        case "done": self = .done(count: max(transfer.filesTotal, 1))
        case "queued": self = .queued
        case "declined": self = .declined
        case "failed": self = .failed(canRetry: transfer.retryable == true)
        default: self = .waiting(canCancel: true)
        }
    }
}

/// A device the pasteboard can be sent to with one press.
public struct RightKitShareBox: Identifiable, Equatable, Sendable {
    public let device: RightKitShareDevice
    public let isDefault: Bool
    /// Offline, but what is on the pasteboard now can wait in its mailbox.
    public let queues: Bool

    public var id: String { device.fingerprint }
    public var isOnline: Bool { device.route != .offline }
    public var isReachable: Bool { isOnline || queues }
}

/// What a send from the pasteboard that waits for a device holds.
public enum RightKitSharePending: Equatable, Sendable {
    case text, image, file
    case files(Int)
}

public struct RightKitShareTimings: Sendable {
    public var choose: TimeInterval
    public var sendStart: TimeInterval
    public var sendProblem: TimeInterval
    public var noteProblem: TimeInterval
    public var note: TimeInterval
    public var afterHover: TimeInterval
    /// How long a send waits for sharing to come up.
    public var heldSend: TimeInterval
    /// How long a sent text waits for its transfer to finish.
    public var receipt: TimeInterval
    /// How long the card of files copied from a device's clipboard stays.
    public var savedClipboard: TimeInterval
    /// How long the card of received files stays.
    public var savedFiles: TimeInterval

    public init(choose: TimeInterval, sendStart: TimeInterval, sendProblem: TimeInterval,
                noteProblem: TimeInterval, note: TimeInterval, afterHover: TimeInterval,
                heldSend: TimeInterval, receipt: TimeInterval,
                savedClipboard: TimeInterval = 4, savedFiles: TimeInterval = 6) {
        self.choose = choose
        self.sendStart = sendStart
        self.sendProblem = sendProblem
        self.noteProblem = noteProblem
        self.note = note
        self.afterHover = afterHover
        self.heldSend = heldSend
        self.receipt = receipt
        self.savedClipboard = savedClipboard
        self.savedFiles = savedFiles
    }
}

/// What a host does with a finished transfer.
public struct RightKitShareAnnouncement: Equatable, Sendable {
    /// Whether the gauge flashes.
    public let rings: Bool
    /// Whether the note or card is put up.
    public let shows: Bool
    /// How long a saved-files card stays; nil for one that is timed by its kind.
    public let seconds: TimeInterval?
}

/// The cards, words and effects behind a ``RightKitShareSession``.
@MainActor
public protocol RightKitShareSessionHost: AnyObject {
    associatedtype Prompt: Equatable

    /// Puts up a new card.
    func showShareCard(_ prompt: Prompt)
    /// Redraws the card that is up, or takes it down with nil.
    func updateShareCard(_ prompt: Prompt?)
    /// True while cards must not time out.
    var shareExpiryHeld: Bool { get }
    var shareShelfOn: Bool { get }
    var shareDefaultDeviceID: String { get }
    var shareMailboxID: String { get }
    /// A send was handed to the engine.
    func shareDelivered()

    func incomingPrompt(_ request: RightKitShareIncoming, saveFolder: String?) -> Prompt
    func choosePrompt() -> Prompt
    func sendingPrompt(_ transfer: RightKitShareTransfer?, peer: RightKitShareDevice, summary: String) -> Prompt
    func notePrompt(title: String, detail: String, problem: Bool, actionLabel: String?) -> Prompt
    func sendSummary(urls: [URL], text: String?) -> String

    func noteSharingStarting()
    func noteSharingStopped(_ error: String?)
    func noteSendNotice(_ text: String)
    /// A send finished well; `detail` is what `quickDetail` held.
    func shareSent(to peer: RightKitShareDevice, detail: String?)
    func announce(_ outcome: RightKitShareOutcome, of transfer: RightKitShareTransfer, saveFolder: String?)
    func showReceivedFiles(_ paths: [String])
    func copyReceivedText(_ text: String)
    func openReceivedLink(_ text: String)
}

/// The card and transfer state of peer sharing: incoming requests and their answer, choosing a
/// device, following a send, and when each card goes away.
@MainActor
public final class RightKitShareSession<Host: RightKitShareSessionHost> {
    public weak var host: Host?
    public let bridge: RightKitShareBridge
    public let history: RightKitShareHistory
    private let timings: RightKitShareTimings
    private let pasteboard: NSPasteboard

    public private(set) var card = RightKitShareCard.none
    /// Said in a note once the next send succeeds.
    public var quickDetail: String?
    private var noteIsProblem = false
    private var noteAction: (@MainActor () -> Void)?
    private var primed = false
    private var seenFinished = Set<String>()
    private var lastNoticeID = 0
    private var cardTimer: Timer?
    private var cardPaused: (left: TimeInterval, evenIfHovered: Bool, card: RightKitShareCard)?
    private var cardEvenIfHovered = false
    private var cardHovered = false
    private var pending: (urls: [URL], text: String?, clipboard: Bool)?
    private var held: (urls: [URL], text: String?, clipboard: Bool, to: String?, at: Date)?
    private var heldTimer: Timer?
    private var lastChoose: Host.Prompt?
    private var sendPeer: RightKitShareDevice?
    private var sentText: [(request: String, text: String, at: Date)] = []
    private var sendSummary = ""
    private var sendRequest: String?
    private var sendTransferID: String?
    private var sendFinished = false

    /// `pasteboard` decides whether an offline computer can take what is on it.
    public init(bridge: RightKitShareBridge, history: RightKitShareHistory, timings: RightKitShareTimings,
                pasteboard: NSPasteboard = .general) {
        self.bridge = bridge
        self.history = history
        self.timings = timings
        self.pasteboard = pasteboard
    }

    // MARK: Devices

    public var devices: [RightKitShareDevice] { (bridge.live?.devices ?? []).filter(\.canSend) }

    public var target: RightKitShareDevice? {
        let list = devices
        return list.count == 1 ? list[0] : nil
    }

    public var pasteDefault: RightKitShareDevice? {
        let id = host?.shareDefaultDeviceID ?? ""
        let list = devices
        let pick: RightKitShareDevice?
        if !id.isEmpty {
            pick = list.first { $0.fingerprint == id }
        } else {
            let desks = list.filter(\.isDesktopPeer)
            pick = desks.count == 1 ? desks[0] : nil
        }
        guard let pick, !pick.isOffline || queuesPaste(pick) else { return nil }
        return pick
    }

    /// An offline computer that can still take clipboard text through the mailbox.
    public func queuesPaste(_ device: RightKitShareDevice) -> Bool {
        guard device.isOffline, device.isComputer, !(host?.shareMailboxID ?? "").isEmpty else { return false }
        return pasteboard.availableType(from: [.string]) != nil
            && !pasteboard.canReadObject(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true])
            && !pasteboard.canReadObject(forClasses: [NSImage.self], options: nil)
    }

    public func isPasteDefault(_ device: RightKitShareDevice) -> Bool {
        let id = host?.shareDefaultDeviceID ?? ""
        if !id.isEmpty { return device.fingerprint == id }
        let desks = devices.filter(\.isDesktopPeer)
        return desks.count == 1 && desks[0].fingerprint == device.fingerprint
    }

    /// Every device that takes sends, the paste default first.
    public var boxes: [RightKitShareBox] {
        devices.map { RightKitShareBox(device: $0, isDefault: isPasteDefault($0), queues: queuesPaste($0)) }
            .sorted { $0.isDefault && !$1.isDefault }
    }

    // MARK: State

    /// Applies a newly read state: receipts, cards, then any send that was waiting for sharing.
    public func apply(_ state: RightKitShareState) {
        settleReceipts(state)
        process(state)
        if state.running { sendHeld() }
    }

    /// Sends what waited for sharing to come up, only to the device chosen for it. While that device
    /// is not there yet the send keeps waiting.
    private func sendHeld() {
        guard let waiting = held else { return }
        guard Date().timeIntervalSince(waiting.at) < timings.heldSend else {
            dropHeld()
            return
        }
        guard let fingerprint = waiting.to else {
            dropHeld()
            send(urls: waiting.urls, text: waiting.text, clipboard: waiting.clipboard)
            return
        }
        let mailbox = !(host?.shareMailboxID ?? "").isEmpty
        guard let device = devices.first(where: { $0.fingerprint == fingerprint }),
              !device.isOffline || (waiting.urls.isEmpty && device.isComputer && mailbox) else { return }
        dropHeld()
        deliver(waiting.urls, waiting.text, clipboard: waiting.clipboard, to: device)
    }

    private func dropHeld() {
        heldTimer?.invalidate()
        heldTimer = nil
        held = nil
    }

    /// The chosen device did not turn up in time: the person chooses again.
    private func giveUpHeld() {
        guard let waiting = held, waiting.to != nil else { return }
        dropHeld()
        pending = (waiting.urls, waiting.text, waiting.clipboard)
        showChoose(refreshing: true)
    }

    private func settleReceipts(_ state: RightKitShareState) {
        var waiting: [(request: String, text: String, at: Date)] = []
        for item in sentText where host?.shareShelfOn == true && Date().timeIntervalSince(item.at) < timings.receipt {
            guard let id = state.sendRequests?[item.request],
                  let transfer = state.transfers.first(where: { $0.direction == "send" && $0.id == id }),
                  !transfer.isOpen else {
                waiting.append(item)
                continue
            }
            if transfer.state == "done" {
                history.rememberShelf(text: item.text, from: transfer.peer)
            }
        }
        sentText = waiting
    }

    private func process(_ new: RightKitShareState) {
        guard let host else { return }
        if !primed {
            primed = true
            for transfer in new.transfers where !transfer.isOpen && !transfer.isQueued { seenFinished.insert(transfer.id) }
            lastNoticeID = new.notice?.id ?? 0
        }
        if card == .choose { refreshChooseCard() }
        if sendPeer != nil { updateSending(new) }
        if case .incoming(let id) = card, !new.incoming.contains(where: { $0.id == id }) {
            clearCard()
        }
        if let request = new.incoming.first {
            if card != .incoming(request.id) {
                stopExpiry()
                show(host.incomingPrompt(request, saveFolder: new.saveDir), as: .incoming(request.id))
            }
            return
        }
        for transfer in new.transfers
        where !transfer.isOpen && !transfer.isQueued && !seenFinished.contains(transfer.id) {
            seenFinished.insert(transfer.id)
            if let outcome = RightKitShareOutcome(transfer) {
                host.announce(keep(outcome, from: transfer.peer), of: transfer, saveFolder: new.saveDir)
            }
        }
        if let notice = new.notice, notice.id > lastNoticeID {
            lastNoticeID = notice.id
            host.noteSendNotice(notice.text)
        }
    }

    /// Remembers what was received, and puts what came from a pasteboard on this one. Pictures from a
    /// pasteboard become PNG files, so the outcome can come back with other paths.
    private func keep(_ outcome: RightKitShareOutcome, from peer: String) -> RightKitShareOutcome {
        switch outcome {
        case .clipboardText(let text):
            history.remember(text: text, from: peer)
            RightKitSharePasteboard.write(text: text)
        case .clipboardFiles(let saved):
            let files = saved.map(RightKitSharePasteboard.asPNG)
            history.remember(files: files, from: peer)
            if !files.isEmpty { RightKitSharePasteboard.write(received: files.map { URL(fileURLWithPath: $0) }) }
            return .clipboardFiles(files)
        case .message(let text):
            history.remember(text: text, from: peer)
        case .files(let files):
            history.remember(files: files, from: peer)
        case .sent, .declined, .failed:
            break
        }
        return outcome
    }

    // MARK: Sending

    public func send(urls: [URL], text: String? = nil, clipboard: Bool = false,
                     to explicit: RightKitShareDevice? = nil) {
        let files = urls.filter { FileManager.default.fileExists(atPath: $0.path) }
        guard !files.isEmpty || !(text ?? "").isEmpty else { return }
        guard let live = bridge.live, live.running else {
            if bridge.state?.error == nil {
                dropHeld()
                let standing = host?.shareDefaultDeviceID ?? ""
                let chosen = explicit?.fingerprint ?? (clipboard && !standing.isEmpty ? standing : nil)
                held = (files, text, clipboard, chosen, Date())
                if chosen != nil {
                    heldTimer = Timer.scheduledTimer(withTimeInterval: timings.heldSend,
                                                     repeats: false) { [weak self] _ in
                        MainActor.assumeIsolated { self?.giveUpHeld() }
                    }
                }
                host?.noteSharingStarting()
                return
            }
            host?.noteSharingStopped(bridge.state?.error)
            return
        }
        guard let device = explicit ?? target else {
            pending = (files, text, clipboard)
            showChoose(refreshing: devices.isEmpty)
            return
        }
        deliver(files, text, clipboard: clipboard, to: device)
    }

    /// What is waiting for a device to be chosen.
    public var waitingToSend: (urls: [URL], text: String?, clipboard: Bool)? { pending }

    /// What waits, when it came from the pasteboard.
    public var pastedToSend: RightKitSharePending? {
        guard let pending, pending.clipboard else { return nil }
        switch pending.urls.count {
        case 0: return .text
        case 1: return RightKitSharePasteboard.isImage(pending.urls[0]) ? .image : .file
        default: return .files(pending.urls.count)
        }
    }

    public func sendWaiting(to fingerprint: String) {
        guard let waiting = pending, let device = devices.first(where: { $0.fingerprint == fingerprint }) else { return }
        pending = nil
        deliver(waiting.urls, waiting.text, clipboard: waiting.clipboard, to: device)
    }

    private func deliver(_ urls: [URL], _ text: String?, clipboard: Bool, to device: RightKitShareDevice) {
        let request = UUID().uuidString
        var body: [String: Any] = [
            "command": "send", "to": device.fingerprint, "paths": urls.map(\.path), "requestId": request,
        ]
        if let text, !text.isEmpty {
            body["text"] = text
            if host?.shareShelfOn == true {
                if sentText.count >= history.tileCap { sentText.removeFirst() }
                let pendingText = String(decoding: text.utf8.prefix(history.textCap + 4), as: UTF8.self)
                sentText.append((request, pendingText, Date()))
            }
        }
        if clipboard { body["clipboard"] = true }
        bridge.command(body)
        beginSending(to: device, urls: urls, text: text, request: request)
        host?.shareDelivered()
    }

    public func refreshDevices() {
        bridge.command(["command": "refresh"])
    }

    public func retry(transfer id: String) {
        sendAgain(id)
    }

    @discardableResult
    private func sendAgain(_ id: String) -> String {
        let request = UUID().uuidString
        bridge.command(["command": "retry", "id": id, "requestId": request])
        return request
    }

    private func beginSending(to device: RightKitShareDevice, urls: [URL], text: String?, request: String) {
        guard let host else { return }
        if case .incoming = card { return }
        sendPeer = device
        sendSummary = host.sendSummary(urls: urls, text: text)
        sendRequest = request
        sendTransferID = nil
        sendFinished = false
        stopExpiry()
        show(host.sendingPrompt(nil, peer: device, summary: sendSummary), as: .sending)
        scheduleExpiry(after: timings.sendStart)
    }

    private func retrySend(id: String, peer: RightKitShareDevice) {
        guard let host else { return }
        sendRequest = sendAgain(id)
        sendTransferID = nil
        sendFinished = false
        stopExpiry()
        show(host.sendingPrompt(nil, peer: peer, summary: sendSummary), as: .sending)
        scheduleExpiry(after: timings.sendStart)
    }

    private func endSend() {
        sendPeer = nil
        sendRequest = nil
        sendTransferID = nil
        sendFinished = false
    }

    private func updateSending(_ new: RightKitShareState) {
        guard let host, let peer = sendPeer else { return }
        // The service may move a request to another transfer, when it changes route.
        if let request = sendRequest, let named = new.sendRequests?[request], named != sendTransferID {
            sendTransferID = named
            sendFinished = false
            stopExpiry()
        }
        guard let transfer = new.transfers.first(where: { $0.id == sendTransferID }) else { return }
        let shown = card == .sending
        switch transfer.state {
        case "cancelled":
            seenFinished.insert(transfer.id)
            if shown { clearCard() }
            endSend()
        case "done", "declined", "failed":
            seenFinished.insert(transfer.id)
            sendFinished = true
            let problem = transfer.state != "done"
            if problem {
                if shown || card == .none {
                    show(host.sendingPrompt(transfer, peer: peer, summary: sendSummary), as: .sending)
                    if !cardHovered { scheduleExpiry(after: timings.sendProblem) }
                } else {
                    endSend()
                }
            } else {
                if shown { clearCard() }
                endSend()
                let detail = quickDetail
                quickDetail = nil
                host.shareSent(to: peer, detail: detail)
            }
        case "queued":
            guard !sendFinished else { return }
            sendFinished = true
            quickDetail = nil
            if shown || card == .none {
                show(host.sendingPrompt(transfer, peer: peer, summary: sendSummary), as: .sending)
                if !cardHovered { scheduleExpiry(after: timings.sendProblem) }
            } else {
                endSend()
            }
        default:
            if shown { host.updateShareCard(host.sendingPrompt(transfer, peer: peer, summary: sendSummary)) }
        }
    }

    private func showChoose(refreshing: Bool) {
        guard let host else { return }
        let prompt = host.choosePrompt()
        lastChoose = prompt
        show(prompt, as: .choose)
        scheduleExpiry(after: timings.choose)
        if refreshing || devices.isEmpty { refreshDevices() }
    }

    private func refreshChooseCard() {
        guard let host else { return }
        let prompt = host.choosePrompt()
        guard prompt != lastChoose else { return }
        lastChoose = prompt
        host.updateShareCard(prompt)
    }

    // MARK: Cards

    /// What arrived from another device is shown only while the person wants this computer to announce
    /// things; a message is a question, so it is always shown.
    public func announcement(of outcome: RightKitShareOutcome, notificationsOn: Bool) -> RightKitShareAnnouncement {
        switch outcome {
        case .clipboardText:
            RightKitShareAnnouncement(rings: true, shows: notificationsOn, seconds: nil)
        case .clipboardFiles:
            RightKitShareAnnouncement(rings: notificationsOn, shows: notificationsOn, seconds: timings.savedClipboard)
        case .files:
            RightKitShareAnnouncement(rings: notificationsOn, shows: notificationsOn, seconds: timings.savedFiles)
        case .sent:
            RightKitShareAnnouncement(rings: true, shows: true, seconds: nil)
        case .message, .declined, .failed:
            RightKitShareAnnouncement(rings: false, shows: true, seconds: nil)
        }
    }

    /// Puts up a card, for `seconds` when given.
    public func show(_ prompt: Host.Prompt, as next: RightKitShareCard, for seconds: TimeInterval? = nil) {
        card = next
        host?.showShareCard(prompt)
        if let seconds { scheduleExpiry(after: seconds) }
    }

    public func showNote(title: String, detail: String, problem: Bool,
                         action: (label: String, run: @MainActor () -> Void)? = nil) {
        guard let host else { return }
        noteIsProblem = problem
        noteAction = action?.run
        show(host.notePrompt(title: title, detail: detail, problem: problem, actionLabel: action?.label), as: .note)
        if problem || action != nil {
            scheduleExpiry(after: timings.noteProblem)
        } else {
            scheduleExpiry(after: timings.note, evenIfHovered: true)
        }
    }

    public func choose(_ choice: RightKitShareChoice) {
        switch card {
        case .incoming(let id):
            switch choice {
            case .accept: bridge.command(["command": "accept", "id": id])
            case .acceptAlways: bridge.command(["command": "accept", "id": id, "always": true])
            default: bridge.command(["command": "decline", "id": id])
            }
            clearCard()
        case .saved(let files):
            if choice == .showFiles { host?.showReceivedFiles(files) }
            clearCard()
        case .message(let text):
            if choice == .copyText { host?.copyReceivedText(text) }
            if choice == .openLink { host?.openReceivedLink(text) }
            clearCard()
        case .choose:
            switch choice {
            case .sendTo(let fingerprint):
                sendWaiting(to: fingerprint)
            case .refresh:
                refreshDevices()
            default:
                pending = nil
                clearCard()
            }
        case .sending:
            if choice == .action, let id = sendTransferID, let peer = sendPeer {
                retrySend(id: id, peer: peer)
                return
            }
            if choice == .cancel, let id = sendTransferID,
               bridge.live?.transfers.first(where: { $0.id == id })?.isOpen == true {
                bridge.command(["command": "cancel", "id": id])
            }
            clearCard()
        case .note:
            let run = noteAction
            noteAction = nil
            clearCard()
            if choice == .action { run?() }
        case .none:
            clearCard()
        }
    }

    public func hover(_ on: Bool) {
        cardHovered = on
        switch card {
        case .note where !noteIsProblem && noteAction == nil:
            break
        case .saved, .note:
            stopExpiry()
            if !on { scheduleExpiry(after: timings.afterHover) }
        case .choose:
            stopExpiry()
            if !on { scheduleExpiry(after: timings.choose) }
        case .sending:
            if on { stopExpiry() } else { scheduleExpiry(after: timings.afterHover) }
        default:
            break
        }
    }

    private func clearCard() {
        stopExpiry()
        cardHovered = false
        guard card != .none else { return }
        if card == .choose { lastChoose = nil }
        if card == .sending, sendFinished || sendTransferID == nil { endSend() }
        card = .none
        host?.updateShareCard(nil)
    }

    private func stopExpiry() {
        cardTimer?.invalidate()
        cardTimer = nil
        cardPaused = nil
    }

    public func holdExpiry(_ held: Bool) {
        if held {
            guard let timer = cardTimer, timer.isValid else { return }
            cardPaused = (max(0, timer.fireDate.timeIntervalSinceNow), cardEvenIfHovered, card)
            timer.invalidate()
            cardTimer = nil
        } else if let paused = cardPaused {
            cardPaused = nil
            guard card == paused.card else { return }
            scheduleExpiry(after: paused.left, evenIfHovered: paused.evenIfHovered)
        }
    }

    public func scheduleExpiry(after seconds: TimeInterval, evenIfHovered: Bool = false) {
        stopExpiry()
        cardEvenIfHovered = evenIfHovered
        if host?.shareExpiryHeld == true {
            cardPaused = (seconds, evenIfHovered, card)
            return
        }
        let shown = card
        cardTimer = Timer.scheduledTimer(withTimeInterval: seconds, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.card == shown, evenIfHovered || !self.cardHovered else { return }
                if shown == .choose { self.pending = nil }
                self.clearCard()
            }
        }
    }
}

/// The short light a finished or live exchange gives: a flash the host names, then chat activity.
@MainActor
public final class RightKitShareRing {
    public enum Chat: Equatable, Sendable {
        case sent(done: Bool, outcome: String, at: Date)
        case received(at: Date)
    }

    private let flashWindow: TimeInterval
    private let chatWindow: TimeInterval
    private var timer: Timer?
    private var lastChat: Date?
    private var flashed: (at: Date, name: String)?
    public var onChange: (() -> Void)?

    public init(flashWindow: TimeInterval, chatWindow: TimeInterval) {
        self.flashWindow = flashWindow
        self.chatWindow = chatWindow
    }

    public var flashing: (at: Date, name: String)? {
        guard let flashed, Date().timeIntervalSince(flashed.at) < flashWindow else { return nil }
        return flashed
    }

    /// Recent chat traffic; nil when it is old or a send ended in a way that shows nothing.
    public func chat(_ activity: RightKitShareChatActivity?) -> Chat? {
        guard let activity, let at = activity.latest, Date().timeIntervalSince(at) < chatWindow else { return nil }
        guard activity.lastWasSent else { return .received(at: at) }
        let outcome = activity.lastOutcome ?? "delivered"
        switch outcome {
        case "delivered", "queued": return .sent(done: true, outcome: outcome, at: at)
        case "held", "sent": return .sent(done: false, outcome: outcome, at: at)
        default: return nil
        }
    }

    public func flash(_ name: String) {
        flashed = (Date(), name)
        redraw(after: flashWindow)
        onChange?()
    }

    public func note(_ activity: RightKitShareChatActivity?) {
        guard let at = activity?.latest, at != lastChat else { return }
        lastChat = at
        timer?.invalidate()
        let remaining = chatWindow - Date().timeIntervalSince(at)
        guard remaining > 0 else { return }
        redraw(after: remaining)
    }

    private func redraw(after seconds: TimeInterval) {
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: seconds + 0.2, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.onChange?() }
        }
    }
}
#endif
