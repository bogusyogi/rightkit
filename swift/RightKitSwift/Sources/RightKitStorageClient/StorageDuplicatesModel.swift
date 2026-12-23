import Foundation
import Observation
import RightKitEngineClient

@MainActor
@Observable
public final class StorageDuplicatesModel {
    public struct Item: Sendable { public let kept: String; public let path: String; public let bytes: Int64 }
    public struct Pending: Sendable {
        public let title: String
        public let items: [Item]
        public init(title: String, items: [Item]) {
            self.title = title
            self.items = items
        }
    }

    @ObservationIgnored private let engine: any EngineClient
    @ObservationIgnored private let copy: StorageModelCopy
    public private(set) var folder = ""
    public private(set) var draft = ""
    public private(set) var report: StorageDuplicateReport?
    public private(set) var removed: Set<String> = []
    public private(set) var busy = false
    public private(set) var error: String?
    public private(set) var notice: String?
    public var pending: Pending?

    public init(engine: any EngineClient, copy: StorageModelCopy) {
        self.engine = engine
        self.copy = copy
    }

    public func prepare() async {
        guard folder.isEmpty, draft.isEmpty else { return }
        if let home = try? await engine.call("home_path", EngineEmpty(), as: String.self) {
            if draft.isEmpty { draft = home }
            if folder.isEmpty { folder = home }
        }
    }

    public func useHome() {
        Task { [self] in
            if let home = try? await engine.call("home_path", EngineEmpty(), as: String.self) { draft = home }
        }
    }

    public func setDraft(_ value: String) { draft = value }

    public func find() {
        let path = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        if path.isEmpty || busy { return }
        busy = true
        error = nil
        notice = nil
        pending = nil
        Task { [self] in
            do {
                let next = try await engine.call("duplicates_scan", StoragePathParams(path: path), as: StorageDuplicateReport.self, timeout: .seconds(1800))
                folder = path
                report = next
                removed = []
            } catch {
                report = nil
                self.error = StorageModel.describe(error)
            }
            busy = false
        }
    }

    public func moveToTrash(_ items: [Item]) {
        pending = nil
        busy = true
        error = nil
        notice = nil
        Task { [self] in
            do {
                let result = try await engine.call(
                    "duplicates_trash",
                    StorageDuplicatesTrashParams(items: items.map { StorageDuplicateTrashItem(kept: $0.kept, path: $0.path) }),
                    as: StorageDuplicatesTrashResult.self,
                    timeout: .seconds(900)
                )
                removed.formUnion(result.moved.map(\.path))
                notice = copy.duplicatesMoved(result.moved.count, result.moved_bytes, result.skipped.count)
                if !result.skipped.isEmpty {
                    error = result.skipped.map { "\(storageShortPath($0.path)): \($0.reason)" }.joined(separator: "\n")
                }
            } catch {
                self.error = StorageModel.describe(error)
            }
            busy = false
        }
    }

    public var groups: [StorageDuplicateGroup] {
        StorageDuplicateRules.remaining(report, removed: removed)
    }

    public func items(kept: String, size: Int64, paths: [String]) -> [Item] {
        paths.map { Item(kept: kept, path: $0, bytes: size) }
    }
}
