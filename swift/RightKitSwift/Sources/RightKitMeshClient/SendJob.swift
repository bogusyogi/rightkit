import Foundation
import Observation

/// The calls a send from the phone makes.
public protocol SendClient: Sendable {
    func sendText(_ text: String, to computer: Computer) async throws -> String?
    func sendFiles(_ urls: [URL], to computer: Computer, progress: @Sendable (Double) -> Void) async throws -> SentFiles
}

extension MeshChatClient: SendClient {}

/// The sentences a send shows. The host supplies every one of them.
public struct SendWording: Sendable {
    public let nothingToPaste: String
    public let sendingText: @Sendable (_ computerName: String) -> String
    public let textOnClipboard: @Sendable (_ computerName: String) -> String
    public let sent: String
    public let sentSavedIn: String
    public let sentSavedTo: String
    public let sentItems: @Sendable (_ count: Int) -> String
    public let sentItemsSavedIn: @Sendable (_ count: Int) -> String
    public let items: @Sendable (_ count: Int) -> String
    public let files: @Sendable (_ count: Int) -> String
    public let folders: @Sendable (_ count: Int) -> String
    public let joiner: String
    public let sending: @Sendable (_ what: String, _ computerName: String) -> String
    public let preparing: @Sendable (_ what: String) -> String
    public let photosUnreadable: String
    public let cancelled: String
    /// The sentence for a failed send. Returning `cancelled` marks it as a cancel rather than a failure.
    public let problem: @Sendable (_ error: any Error, _ computerName: String) -> String

    public init(
        nothingToPaste: String,
        sendingText: @escaping @Sendable (_ computerName: String) -> String,
        textOnClipboard: @escaping @Sendable (_ computerName: String) -> String,
        sent: String,
        sentSavedIn: String,
        sentSavedTo: String,
        sentItems: @escaping @Sendable (_ count: Int) -> String,
        sentItemsSavedIn: @escaping @Sendable (_ count: Int) -> String,
        items: @escaping @Sendable (_ count: Int) -> String,
        files: @escaping @Sendable (_ count: Int) -> String,
        folders: @escaping @Sendable (_ count: Int) -> String,
        joiner: String,
        sending: @escaping @Sendable (_ what: String, _ computerName: String) -> String,
        preparing: @escaping @Sendable (_ what: String) -> String,
        photosUnreadable: String,
        cancelled: String,
        problem: @escaping @Sendable (_ error: any Error, _ computerName: String) -> String
    ) {
        self.nothingToPaste = nothingToPaste
        self.sendingText = sendingText
        self.textOnClipboard = textOnClipboard
        self.sent = sent
        self.sentSavedIn = sentSavedIn
        self.sentSavedTo = sentSavedTo
        self.sentItems = sentItems
        self.sentItemsSavedIn = sentItemsSavedIn
        self.items = items
        self.files = files
        self.folders = folders
        self.joiner = joiner
        self.sending = sending
        self.preparing = preparing
        self.photosUnreadable = photosUnreadable
        self.cancelled = cancelled
        self.problem = problem
    }
}

/// One send at a time to a computer: its phase, progress, cancel and result.
@MainActor @Observable
public final class SendJob {
    public enum Phase: Equatable {
        case idle
        case confirmText(String)
        case working(label: String, fraction: Double?, waitingSince: Date?)
        case sent(summary: String, place: String?)
        case failed(String)
        case notice(String)
    }

    public private(set) var phase: Phase = .idle
    /// The text being written for the computer.
    public var draft = ""
    public private(set) var successes = 0
    public private(set) var failures = 0
    private var task: Task<Void, Never>?
    private let wording: SendWording

    public init(wording: SendWording) {
        self.wording = wording
    }

    public var isBusy: Bool {
        if case .working = phase { return true }
        return false
    }

    public func reset() { phase = .idle }

    /// A desktop that has not taken the send after 3 seconds is waiting for its owner to accept it.
    public nonisolated static func isWaitingForAccept(_ computer: Computer, since: Date?, now: Date) -> Bool {
        guard computer.platform.hasDesktopSections, let since else { return false }
        return now.timeIntervalSince(since) >= 3
    }

    /// How much a pasted text holds. The lines are those with text, or nil when there is at most one.
    public nonisolated static func size(of text: String) -> (characters: Int, lines: Int?) {
        let lines = text.split(whereSeparator: \.isNewline).count
        return (text.count, lines > 1 ? lines : nil)
    }

    public func preparePaste(_ text: String) {
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            phase = .notice(wording.nothingToPaste)
        } else {
            phase = .confirmText(text)
        }
    }

    public var canSendDraft: Bool { !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    /// Sends the draft and empties it. A blank draft stays and nothing is sent.
    public func sendDraft(to computer: Computer, client: any SendClient) {
        guard canSendDraft else { return }
        let text = draft
        draft = ""
        sendText(text, to: computer, client: client)
    }

    public func sendText(_ text: String, to computer: Computer, client: any SendClient) {
        let wording = wording
        run(label: wording.sendingText(computer.name), computer: computer) {
            let folder = try await client.sendText(text, to: computer)
            if computer.platform.hasDesktopSections { return (wording.textOnClipboard(computer.name), nil) }
            return (folder == nil ? wording.sent : wording.sentSavedIn, folder)
        }
    }

    public func sendFiles(_ urls: [URL], to computer: Computer, client: any SendClient) {
        let label = wording.sending(describe(urls), computer.name)
        run(label: label, computer: computer) {
            let sent = try await client.sendFiles(urls, to: computer) { value in
                Task { @MainActor in self.progress(value) }
            }
            return self.result(sent)
        }
    }

    /// Sends items the host must first copy into files. `load` gives nil for an item with nothing to send;
    /// `discard` removes the copies afterwards, however the send ended.
    public func sendLoaded<Item: Sendable>(
        _ items: [Item], to computer: Computer, client: any SendClient,
        load: @escaping @MainActor (Item) async throws -> URL?,
        discard: @escaping @MainActor ([URL]) -> Void
    ) {
        let noun = wording.items(items.count)
        run(label: wording.preparing(noun), computer: computer, waitsForAccept: false) {
            var urls: [URL] = []
            defer { discard(urls) }
            for item in items {
                try Task.checkCancellation()
                if let url = try await load(item) { urls.append(url) }
            }
            guard !urls.isEmpty else { throw PhotoLoadError() }
            self.phase = .working(label: self.wording.sending(noun, computer.name), fraction: 0, waitingSince: .now)
            let sent = try await client.sendFiles(urls, to: computer) { value in
                Task { @MainActor in self.progress(value) }
            }
            return self.result(sent)
        }
    }

    public func cancel() {
        task?.cancel()
    }

    private func progress(_ value: Double) {
        guard case .working(let label, _, let waiting) = phase else { return }
        phase = .working(label: label, fraction: value, waitingSince: value > 0 ? nil : waiting)
    }

    private func run(label: String, computer: Computer, waitsForAccept: Bool = true,
                     _ work: @escaping @MainActor () async throws -> (String, String?)) {
        task?.cancel()
        phase = .working(label: label, fraction: nil, waitingSince: waitsForAccept ? .now : nil)
        task = Task {
            do {
                let (summary, place) = try await work()
                phase = .sent(summary: summary, place: place)
                successes += 1
            } catch is CancellationError {
                phase = .notice(wording.cancelled)
            } catch is PhotoLoadError {
                phase = .failed(wording.photosUnreadable)
                failures += 1
            } catch {
                let sentence = wording.problem(error, computer.name)
                phase = sentence == wording.cancelled ? .notice(sentence) : .failed(sentence)
                if sentence != wording.cancelled { failures += 1 }
            }
        }
    }

    private struct PhotoLoadError: Error {}

    private func result(_ sent: SentFiles) -> (String, String?) {
        if sent.sample.isEmpty { return (sent.count == 1 ? wording.sent : wording.sentItems(sent.count), sent.folder) }
        if sent.count == 1 { return (wording.sentSavedTo, sent.sample.first) }
        return (wording.sentItemsSavedIn(sent.count), sent.folder ?? Self.commonFolder(sent.sample) ?? sent.sample.first)
    }

    public static func commonFolder(_ paths: [String]) -> String? {
        guard let first = paths.first else { return nil }
        let separator: Character = first.contains("\\") ? "\\" : "/"
        let split = paths.map { $0.split(separator: separator, omittingEmptySubsequences: false).dropLast() }
        guard var common = split.first.map(Array.init) else { return nil }
        for parts in split.dropFirst() {
            common = Array(zip(common, parts).prefix { $0 == $1 }.map(\.0))
        }
        let joined = common.joined(separator: String(separator))
        return joined.isEmpty ? nil : joined
    }

    private func describe(_ urls: [URL]) -> String {
        let folders = urls.filter(\.hasDirectoryPath).count
        let files = urls.count - folders
        var parts: [String] = []
        if files > 0 { parts.append(wording.files(files)) }
        if folders > 0 { parts.append(wording.folders(folders)) }
        if urls.count == 1, let only = urls.first { return only.lastPathComponent }
        return parts.joined(separator: wording.joiner)
    }
}
