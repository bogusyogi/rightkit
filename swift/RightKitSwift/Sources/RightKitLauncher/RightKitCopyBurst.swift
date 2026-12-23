#if os(macOS)
import AppKit
import Combine
import RightKitAccessibility
import RightKitHotkeys

public typealias RightKitBurstPart = (type: NSPasteboard.PasteboardType, data: Data)

/// Entries copied in quick succession, pasted one at a time or as one selected batch.
public final class RightKitPasteBurstQueue: @unchecked Sendable {
    private struct Entry {
        let id: String
        let items: [[RightKitBurstPart]]
    }

    private let lock = NSLock()
    private var entries: [Entry] = []
    private var selected: Set<String> = []
    private var generation = 0
    private let marks: [(type: NSPasteboard.PasteboardType, value: String)]

    /// `marks` are strings put on the first item, by which the host knows its own writes.
    public init(marks: [(type: NSPasteboard.PasteboardType, value: String)]) {
        self.marks = marks
    }

    public var ids: [String] { lock.lock(); defer { lock.unlock() }; return entries.map { $0.id } }
    public var selection: Set<String> { lock.lock(); defer { lock.unlock() }; return selected }
    public var isEmpty: Bool { lock.lock(); defer { lock.unlock() }; return entries.isEmpty }
    public var currentGeneration: Int { lock.lock(); defer { lock.unlock() }; return generation }

    public func contains(_ id: String) -> Bool {
        lock.lock(); defer { lock.unlock() }
        return entries.contains { $0.id == id }
    }

    public func reset(_ list: [(id: String, items: [[RightKitBurstPart]])]) {
        lock.lock()
        entries = list.map { Entry(id: $0.id, items: $0.items) }
        selected = []
        generation += 1
        lock.unlock()
    }

    public func append(_ id: String, _ items: [[RightKitBurstPart]]) {
        lock.lock()
        entries.append(Entry(id: id, items: items))
        generation += 1
        lock.unlock()
    }

    public func toggle(_ id: String) {
        lock.lock()
        if entries.contains(where: { $0.id == id }) {
            if selected.contains(id) { selected.remove(id) } else { selected.insert(id) }
        }
        generation += 1
        lock.unlock()
    }

    public func nextBatch() -> [[RightKitBurstPart]]? {
        lock.lock(); defer { lock.unlock() }
        return Self.batch(entries, selected)?.items
    }

    public func newest() -> [[RightKitBurstPart]]? {
        lock.lock(); defer { lock.unlock() }
        return entries.last.map { Self.combine([$0.items]) }
    }

    /// Writes the next batch to the pasteboard and drops it. Nil when nothing was written.
    public func pasteNow() -> Int? {
        lock.lock(); defer { lock.unlock() }
        guard let batch = Self.batch(entries, selected) else { return nil }
        guard write(batch.items) else { return nil }
        entries.removeAll { batch.ids.contains($0.id) }
        selected = []
        generation += 1
        return generation
    }

    private static func batch(_ entries: [Entry], _ selected: Set<String>)
        -> (ids: Set<String>, items: [[RightKitBurstPart]])? {
        guard !entries.isEmpty else { return nil }
        let due = selected.isEmpty ? [entries[0]] : entries.filter { selected.contains($0.id) }
        guard !due.isEmpty else { return nil }
        return (Set(due.map { $0.id }), combine(due.map { $0.items }))
    }

    public static func combine(_ lists: [[[RightKitBurstPart]]]) -> [[RightKitBurstPart]] {
        if lists.count == 1 { return lists[0] }
        let textOnly = lists.allSatisfy { list in
            list.count == 1 && list[0].contains { $0.type == .string }
                && !list[0].contains { $0.type == .png || $0.type == .fileURL }
        }
        if textOnly {
            let joined = lists.compactMap { list in
                list[0].first { $0.type == .string }.flatMap { String(data: $0.data, encoding: .utf8) }
            }.joined(separator: "\n")
            return [[(type: .string, data: Data(joined.utf8))]]
        }
        return lists.flatMap { $0 }
    }

    @discardableResult
    public func write(_ items: [[RightKitBurstPart]]) -> Bool {
        guard !items.isEmpty else { return false }
        var objects: [NSPasteboardItem] = []
        for (index, parts) in items.enumerated() {
            let object = NSPasteboardItem()
            for part in parts { object.setData(part.data, forType: part.type) }
            if index == 0 {
                for mark in marks { object.setString(mark.value, forType: mark.type) }
            }
            objects.append(object)
        }
        let board = NSPasteboard.general
        board.clearContents()
        return board.writeObjects(objects)
    }
}

/// Starts when two different entries are copied within `windowSeconds`, stages the next one on the
/// pasteboard, and moves on at each Command-V. Ends when empty, dismissed, or idle.
@MainActor
public final class RightKitCopyBurst: ObservableObject {
    public struct Dot: Identifiable, Equatable, Sendable {
        public let id: String
        public var selected: Bool
    }

    @Published public private(set) var dots: [Dot] = []

    private let windowSeconds: Double
    private let idleSeconds: TimeInterval
    private let queue: RightKitPasteBurstQueue
    private let makeTap: () -> RightKitWatchedEventTap
    private var hub: RightKitWatchedEventTap?
    private var token: RightKitEventTapToken?
    private var lastCopy: (id: String, at: Double)?
    private var idleWork: DispatchWorkItem?

    public var isEnabled: () -> Bool = { false }
    /// The pasteboard parts of a stored entry, or nil when it cannot join a burst.
    public var parts: (String) -> [[RightKitBurstPart]]? = { _ in nil }
    /// The burst wrote the pasteboard.
    public var onWrite: () -> Void = {}
    /// A batch was pasted or the burst ended.
    public var onAdvance: () -> Void = {}

    public init(windowSeconds: Double, idleSeconds: TimeInterval, queue: RightKitPasteBurstQueue,
                makeTap: @escaping () -> RightKitWatchedEventTap) {
        self.windowSeconds = windowSeconds
        self.idleSeconds = idleSeconds
        self.queue = queue
        self.makeTap = makeTap
    }

    public var isActive: Bool { hub != nil }

    public func noteCopy(id: String, at: Double) {
        guard isEnabled() else { return }
        let previous = lastCopy
        lastCopy = (id, at)
        if isActive {
            if !queue.contains(id), let next = parts(id) {
                queue.append(id, next)
                changed()
            } else {
                touch()
            }
            return
        }
        guard let previous, previous.id != id, at - previous.at >= 0, at - previous.at < windowSeconds,
              let first = parts(previous.id), let second = parts(id), startTap() else { return }
        queue.reset([(previous.id, first), (id, second)])
        changed()
    }

    public func toggle(_ id: String) {
        queue.toggle(id)
        changed()
    }

    public func dismiss() { end(leaveNewest: true) }

    private func startTap() -> Bool {
        guard hub == nil, RightKitAXTrust.isTrusted() else { return hub != nil }
        let hub = makeTap()
        guard hub.start() else { return false }
        let queue = queue
        token = hub.register(priority: 0) { [weak self] type, event in
            guard type == .keyDown,
                  event.getIntegerValueField(.keyboardEventKeycode) == 9,
                  event.flags.contains(.maskCommand),
                  event.flags.intersection([.maskShift, .maskAlternate, .maskControl]).isEmpty,
                  event.getIntegerValueField(.keyboardEventAutorepeat) == 0,
                  queue.pasteNow() != nil
            else { return .pass }
            DispatchQueue.main.async { [weak self] in
                MainActor.assumeIsolated { self?.pasted() }
            }
            return .pass
        }
        self.hub = hub
        return true
    }

    private func stopTap() {
        if let token { hub?.unregister(token) }
        hub?.stop()
        hub = nil
        token = nil
    }

    private func pasted() {
        guard isActive else { return }
        refresh()
        touch()
        onAdvance()
        if queue.isEmpty { end(leaveNewest: false) }
    }

    private func changed() {
        refresh()
        if let batch = queue.nextBatch(), queue.write(batch) { onWrite() }
        touch()
    }

    private func refresh() {
        let selected = queue.selection
        dots = queue.ids.map { Dot(id: $0, selected: selected.contains($0)) }
    }

    private func touch() {
        idleWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated { self?.end(leaveNewest: true) }
        }
        idleWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + idleSeconds, execute: work)
    }

    public func end(leaveNewest: Bool) {
        guard isActive else { return }
        idleWork?.cancel(); idleWork = nil
        stopTap()
        if leaveNewest, let items = queue.newest(), queue.write(items) { onWrite() }
        queue.reset([])
        dots = []
        onAdvance()
    }
}
#endif
