import Foundation

/// The app's processing queue, as the coordinator feeds it.
@MainActor
public protocol SendProcessQueue: AnyObject {
    /// A link or other typed input.
    func queueInput(_ input: String)
    func queuePasted(_ text: String)
    /// Must copy the file before returning; the caller deletes it afterwards.
    func queueImportedFile(at url: URL, originalName: String)
}

/// What the coordinator tells the user; the app supplies the words.
public struct SendMessages: Sendable {
    public let clipboardUnreadable: String
    public let clipboardImageUnreadable: String

    public init(clipboardUnreadable: String, clipboardImageUnreadable: String) {
        self.clipboardUnreadable = clipboardUnreadable
        self.clipboardImageUnreadable = clipboardImageUnreadable
    }
}

/// What the offer dialog is about.
public enum SendSubject: Equatable {
    case clipboard(ClipboardOffer)
    /// Staged copies of picked photos/files; deleted once handled.
    case files([URL])
}

public enum SendStatus: Equatable {
    case sending(alias: String, fraction: Double)
    case sent(alias: String)
    case failed(alias: String, message: String)
}

#if os(iOS)
import Combine
import Photos
import UIKit

/// Owns the engine, the discovered peers, the clipboard offer and the
/// Process / Send dispatch. Views observe it; the engine stays behind
/// `SendEngine`.
@MainActor
public final class SendCoordinator: ObservableObject {
    @Published public private(set) var peers: [SendPeer] = []
    @Published public var pending: SendSubject?
    @Published public private(set) var status: SendStatus?
    /// Shown when something cannot be processed.
    @Published public var notice: String?

    public var hasPeers: Bool { !peers.isEmpty }

    public let engine: SendEngine
    public let receive: ReceiveStore
    private let queue: SendProcessQueue
    public let destination: ReceivedFileDestination
    private let gate: ClipboardOfferGate
    private let pasteboard: PasteboardReading
    private let messages: SendMessages
    /// Peers appear a moment after start; wait briefly so a fresh launch offers
    /// "Send to" choices instead of racing discovery.
    private let discoveryGrace: Duration
    private var started = false
    private var tasks: [Task<Void, Never>] = []
    private var statusClear: Task<Void, Never>?

    public init(
        engine: SendEngine,
        queue: SendProcessQueue,
        receive: ReceiveStore,
        destination: ReceivedFileDestination,
        messages: SendMessages,
        pasteboard: PasteboardReading = UIPasteboard.general,
        defaults: UserDefaults = .standard,
        discoveryGrace: Duration = .milliseconds(800)
    ) {
        self.engine = engine
        self.queue = queue
        self.receive = receive
        self.pasteboard = pasteboard
        self.destination = destination
        self.messages = messages
        self.gate = ClipboardOfferGate(pasteboard: pasteboard, defaults: defaults)
        self.discoveryGrace = discoveryGrace
    }

    // MARK: - Lifecycle

    /// App became active: start (or resume) the engine, then look at the clipboard.
    public func appDidBecomeActive() {
        Task { [weak self] in
            guard let self else { return }
            if started {
                await engine.resume()
            } else {
                started = true
                let peerStream = engine.peerUpdates()
                let itemStream = engine.receivedItems()
                let offerStream = engine.incomingOffers()
                tasks.append(Task { [weak self] in
                    for await offer in offerStream { self?.enqueueOffer(offer) }
                })
                tasks.append(Task { [weak self] in
                    for await peers in peerStream { self?.peers = peers }
                })
                tasks.append(Task { [weak self] in
                    for await item in itemStream { await self?.handleReceived(item) }
                })
                await engine.start()
            }
            try? await Task.sleep(for: discoveryGrace)
            offerClipboardIfNew()
        }
    }

    public func appDidEnterBackground() {
        Task { await engine.suspend() }
    }

    // MARK: - Offers

    public func offerClipboardIfNew() {
        guard pending == nil, let offer = gate.pendingOffer() else { return }
        gate.markHandled(offer)
        pending = .clipboard(offer)
    }

    /// Picked photos/files. With no computers around this is exactly the old
    /// behaviour: the caller queues them itself.
    public func offer(files: [URL]) {
        // A replaced offer's staged copies would otherwise be orphaned.
        if case .files(let old) = pending {
            old.filter { !files.contains($0) }.forEach(SendStaging.remove)
        }
        pending = .files(files)
    }

    public var currentChoices: [SendChoice] { SendChoice.choices(peers: peers) }

    public func choose(_ choice: SendChoice) {
        guard let subject = pending else { return }
        pending = nil
        switch choice {
        case .process: process(subject)
        case .send(let peer): send(subject, to: peer)
        }
    }

    public func dismissOffer() {
        guard let subject = pending else { return }
        pending = nil
        if case .files(let urls) = subject { urls.forEach(SendStaging.remove) }
    }

    // MARK: - Incoming items

    /// Pictures from a proven, trusted sender go straight to Photos (add-only
    /// access, asked once by the system); everything else lands as a row.
    public func handleReceived(_ item: ReceivedItem) async {
        if case .picture(let url, let name) = item.kind, item.fromTrustedProvenSender {
            do {
                try await PhotosSaver.save(imageAt: url)
                try? FileManager.default.removeItem(at: url)
                receive.addNotice(.init(place: .photos, name: name, senderAlias: item.senderAlias))
                return
            } catch {
                // Permission denied or save failed: keep it as a row so Share
                // can still save it.
            }
        }
        // Files are saved without asking only from a certificate-proven,
        // trusted sender; anything else stays a row, like a picture, so the
        // user decides (Share) what happens to it.
        if case .file(let url, let name, _, _) = item.kind, item.fromTrustedProvenSender,
           let saved = try? destination.save(url, as: name) {
            try? FileManager.default.removeItem(at: url)
            receive.addNotice(.init(
                place: .files, name: saved.url.lastPathComponent,
                senderAlias: item.senderAlias, message: saved.fallbackMessage
            ))
            return
        }
        receive.add(item)
    }

    // MARK: - Incoming offers

    /// The app enforces the rule itself: an auto-accepted offer (proven and
    /// trusted) is the engine's to handle and is never shown; every other offer
    /// waits for the user and is never accepted by the app on its own.
    private func enqueueOffer(_ offer: IncomingOffer) {
        guard !offer.autoAccepted else { return }
        receive.addOffer(offer)
    }

    public func accept(_ offer: IncomingOffer) {
        receive.removeOffer(offer.id)
        Task { await engine.accept(offer) }
    }

    public func decline(_ offer: IncomingOffer) {
        receive.removeOffer(offer.id)
        Task { await engine.decline(offer) }
    }

    // MARK: - Importing

    /// Picked files: with computers around, staged copies are offered
    /// (Process or Send to); otherwise they are queued directly.
    public func importFiles(_ urls: [URL]) {
        if hasPeers {
            let staged: [URL] = urls.compactMap { url in
                let scoped = url.startAccessingSecurityScopedResource()
                defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                return SendStaging.stage(url)
            }
            if !staged.isEmpty { offer(files: staged) }
            return
        }
        for url in urls {
            let scoped = url.startAccessingSecurityScopedResource()
            queue.queueImportedFile(at: url, originalName: url.lastPathComponent)
            if scoped { url.stopAccessingSecurityScopedResource() }
        }
    }

    /// Picked media that has no file URL: each item is loaded in turn, written to
    /// a temp file that keeps its extension, then offered or queued.
    public func importMedia<Item: Sendable>(
        _ items: [Item],
        load: @MainActor (Item) async -> (data: Data, fileExtension: String)?
    ) async {
        let offerToPeers = hasPeers
        var staged: [URL] = []
        for item in items {
            guard let media = await load(item) else { continue }
            let name = "\(UUID().uuidString).\(media.fileExtension)"
            let url = FileManager.default.temporaryDirectory.appendingPathComponent(name)
            guard (try? media.data.write(to: url)) != nil else { continue }
            if offerToPeers { staged.append(url); continue }
            queue.queueImportedFile(at: url, originalName: name)
            try? FileManager.default.removeItem(at: url)
        }
        if !staged.isEmpty { offer(files: staged) }
    }

    // MARK: - Received items

    /// Queue a received link and drop its row.
    public func processReceivedLink(_ url: URL, itemID: UUID) {
        queue.queueInput(url.absoluteString)
        receive.remove(itemID)
    }

    /// Queue received text and drop its row.
    public func processReceivedText(_ text: String, itemID: UUID) {
        queue.queuePasted(text)
        receive.remove(itemID)
    }

    // MARK: - Process

    private func process(_ subject: SendSubject) {
        switch subject {
        case .clipboard(let offer):
            // First content read: may show the system "Allow Paste" prompt.
            switch offer.kind {
            case .link, .text:
                let text = (offer.kind == .link ? pasteboard.url?.absoluteString : nil) ?? pasteboard.string
                guard let text = text?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else {
                    notice = messages.clipboardUnreadable
                    return
                }
                queue.queuePasted(text)
            case .image:
                guard let url = stageClipboardImage() else {
                    notice = messages.clipboardImageUnreadable
                    return
                }
                queue.queueImportedFile(at: url, originalName: url.lastPathComponent)
                try? FileManager.default.removeItem(at: url)
            }
        case .files(let urls):
            for url in urls {
                queue.queueImportedFile(at: url, originalName: url.lastPathComponent)
                SendStaging.remove(url)
            }
        }
    }

    // MARK: - Send

    private func send(_ subject: SendSubject, to peer: SendPeer) {
        setStatus(.sending(alias: peer.alias, fraction: 0))
        let progress: @MainActor (Double) -> Void = { [weak self] fraction in
            self?.status = .sending(alias: peer.alias, fraction: fraction)
        }
        Task {
            var cleanup: [URL] = []
            let result: SendResult
            switch subject {
            case .clipboard(let offer):
                switch offer.kind {
                case .link, .text:
                    let text = (offer.kind == .link ? pasteboard.url?.absoluteString : nil) ?? pasteboard.string
                    if let text, !text.isEmpty {
                        result = await engine.sendText(to: peer, text: text, clipboard: true, progress: progress)
                    } else {
                        result = .failed(messages.clipboardUnreadable)
                    }
                case .image:
                    if let url = stageClipboardImage() {
                        cleanup = [url]
                        result = await engine.sendFiles(to: peer, urls: [url], clipboard: true, progress: progress)
                    } else {
                        result = .failed(messages.clipboardImageUnreadable)
                    }
                }
            case .files(let urls):
                cleanup = urls
                result = await engine.sendFiles(to: peer, urls: urls, clipboard: false, progress: progress)
            }
            cleanup.forEach(SendStaging.remove)
            switch result {
            case .sent: setStatus(.sent(alias: peer.alias), clearAfter: .seconds(2.5))
            case .failed(let message): setStatus(.failed(alias: peer.alias, message: message), clearAfter: .seconds(4))
            }
        }
    }

    private func setStatus(_ new: SendStatus, clearAfter: Duration? = nil) {
        statusClear?.cancel()
        status = new
        guard let clearAfter else { return }
        statusClear = Task { [weak self] in
            try? await Task.sleep(for: clearAfter)
            guard !Task.isCancelled else { return }
            self?.status = nil
        }
    }

    private func stageClipboardImage() -> URL? {
        guard let image = pasteboard.image, let data = image.pngData() else { return nil }
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("clipboard-\(UUID().uuidString).png")
        guard (try? data.write(to: url)) != nil else { return nil }
        return url
    }
}

enum PhotosSaver {
    struct Denied: Error {}

    /// Add-only authorization: the app can add pictures but never read the library.
    static func save(imageAt url: URL) async throws {
        let status = await PHPhotoLibrary.requestAuthorization(for: .addOnly)
        guard status == .authorized || status == .limited else { throw Denied() }
        try await PHPhotoLibrary.shared().performChanges {
            PHAssetCreationRequest.creationRequestForAssetFromImage(atFileURL: url)
        }
    }
}
#endif
