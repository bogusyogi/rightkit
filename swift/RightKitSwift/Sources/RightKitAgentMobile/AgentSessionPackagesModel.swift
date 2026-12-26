#if !os(watchOS)
import Foundation
import Observation
import RightKitTranscriptContent

/// The engine's journal calls an imported package is written through.
public struct AgentSessionPackageJournal: Sendable {
    public let repair: @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int32
    public let append: @convention(c) (
        UnsafePointer<CChar>?, UnsafePointer<CChar>?, UnsafePointer<CChar>?, UnsafePointer<CChar>?
    ) -> Int64

    public init(
        repair: @escaping @convention(c) (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> Int32,
        append: @escaping @convention(c) (
            UnsafePointer<CChar>?, UnsafePointer<CChar>?, UnsafePointer<CChar>?, UnsafePointer<CChar>?
        ) -> Int64
    ) {
        self.repair = repair
        self.append = append
    }
}

/// The words the package screen shows or writes; the host supplies them.
public struct AgentSessionPackageLabels: Sendable {
    public var untitledPackage: String
    public var fileNameFallback: String
    public var noPackageReturned: String
    public var unsafeIdentifier: String
    public var pathOutsideWorkspace: String
    public var journalUnavailable: String
    public var emptyEvent: @Sendable (_ sequence: UInt64) -> String
    public var eventNotUTF8: @Sendable (_ sequence: UInt64) -> String
    public var appendFailed: @Sendable (_ position: Int, _ total: Int) -> String
    public var exported: @Sendable (_ fileName: String) -> String
    public var importedTitle: @Sendable (_ title: String) -> String
    public var imported: @Sendable (_ count: Int, _ sessionTitle: String) -> String

    public init(
        untitledPackage: String,
        fileNameFallback: String,
        noPackageReturned: String,
        unsafeIdentifier: String,
        pathOutsideWorkspace: String,
        journalUnavailable: String,
        emptyEvent: @escaping @Sendable (_ sequence: UInt64) -> String,
        eventNotUTF8: @escaping @Sendable (_ sequence: UInt64) -> String,
        appendFailed: @escaping @Sendable (_ position: Int, _ total: Int) -> String,
        exported: @escaping @Sendable (_ fileName: String) -> String,
        importedTitle: @escaping @Sendable (_ title: String) -> String,
        imported: @escaping @Sendable (_ count: Int, _ sessionTitle: String) -> String
    ) {
        self.untitledPackage = untitledPackage
        self.fileNameFallback = fileNameFallback
        self.noPackageReturned = noPackageReturned
        self.unsafeIdentifier = unsafeIdentifier
        self.pathOutsideWorkspace = pathOutsideWorkspace
        self.journalUnavailable = journalUnavailable
        self.emptyEvent = emptyEvent
        self.eventNotUTF8 = eventNotUTF8
        self.appendFailed = appendFailed
        self.exported = exported
        self.importedTitle = importedTitle
        self.imported = imported
    }
}

/// Where packages and the runtime journal live under a workspace, and which target exports them.
public struct AgentSessionPackageConfiguration: Sendable {
    public var packagesDirectory: String
    public var runtimeDirectory: String
    public var sourceTarget: String
    public var labels: AgentSessionPackageLabels

    public init(
        packagesDirectory: String, runtimeDirectory: String, sourceTarget: String,
        labels: AgentSessionPackageLabels
    ) {
        self.packagesDirectory = packagesDirectory
        self.runtimeDirectory = runtimeDirectory
        self.sourceTarget = sourceTarget
        self.labels = labels
    }
}

/// Session packages in one workspace: list, export the open chat, and import with sanitising.
@MainActor
@Observable
public final class AgentSessionPackagesModel {
    public struct Entry: Identifiable, Equatable {
        public let url: URL
        public let title: String
        public let cursor: UInt64
        public let date: Date
        public var id: URL { url }
    }

    public private(set) var entries: [Entry] = []
    public private(set) var message: String?
    public private(set) var error: String?
    public private(set) var isBusy = false

    private let configuration: AgentSessionPackageConfiguration
    private let runtime: LocalRuntimeBridge
    private let journal: AgentSessionPackageJournal

    public init(
        configuration: AgentSessionPackageConfiguration,
        runtime: LocalRuntimeBridge,
        journal: AgentSessionPackageJournal
    ) {
        self.configuration = configuration
        self.runtime = runtime
        self.journal = journal
    }

    private func packagesDirectory(_ root: URL) -> URL {
        root.appendingPathComponent(configuration.packagesDirectory, isDirectory: true)
    }

    private func storageDirectory(_ root: URL) -> String {
        root.appendingPathComponent(configuration.runtimeDirectory, isDirectory: true).path
    }

    public func reload(root: URL) {
        let urls = (try? FileManager.default.contentsOfDirectory(
            at: packagesDirectory(root),
            includingPropertiesForKeys: nil
        )) ?? []
        entries = urls
            .filter { $0.pathExtension.lowercased() == "json" }
            .compactMap { url -> Entry? in
                guard let data = try? Data(contentsOf: url),
                      let package = try? RightKitSessionPackageImporter.decode(data) else { return nil }
                return Entry(
                    url: url,
                    title: title(fromFileName: url.deletingPathExtension().lastPathComponent),
                    cursor: package.cursor,
                    date: Date(timeIntervalSince1970: TimeInterval(package.exportedAtMs) / 1000)
                )
            }
            .sorted { $0.date > $1.date }
    }

    private func title(fromFileName name: String) -> String {
        var parts = name.split(separator: "-").map(String.init)
        if let last = parts.last, Int(last) != nil { parts.removeLast() }
        let title = parts.joined(separator: " ")
        return title.isEmpty ? configuration.labels.untitledPackage : title
    }

    private func slug(_ title: String) -> String {
        let mapped = title.lowercased().map { $0.isLetter || $0.isNumber ? $0 : "-" }
        let collapsed = String(mapped).split(separator: "-").joined(separator: "-")
        let trimmed = String(collapsed.prefix(40))
        return trimmed.isEmpty ? configuration.labels.fileNameFallback : trimmed
    }

    public func exportChat(sessionID: String, sessionTitle: String, workspaceName: String, root: URL) async {
        isBusy = true
        message = nil
        error = nil
        defer { isBusy = false }
        do {
            let nowMs = UInt64(Date().timeIntervalSince1970 * 1000)
            let value = try await runtime.exportSessionPackage(
                LocalRuntimeBridge.SessionPackageExportRequest(
                    storageDir: storageDirectory(root),
                    sessionId: sessionID,
                    sinceCursor: nil,
                    workspaceName: workspaceName,
                    workspaceIdentityKey: nil,
                    sourceTarget: configuration.sourceTarget,
                    hostLabel: nil,
                    exportedAtMs: nowMs
                )
            )
            let data: Data
            if let text = value as? String, let encoded = text.data(using: .utf8) {
                data = encoded
            } else if let value, JSONSerialization.isValidJSONObject(value) {
                data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
            } else {
                throw PackageFailure(configuration.labels.noPackageReturned)
            }
            _ = try RightKitSessionPackageImporter.decode(data)
            let directory = packagesDirectory(root)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            let name = "\(slug(sessionTitle))-\(nowMs / 1000).json"
            try data.write(to: directory.appendingPathComponent(name), options: .atomic)
            message = configuration.labels.exported(name)
            reload(root: root)
        } catch {
            self.error = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    /// Imports a package as a new record that keeps `session`'s provider, model and permission settings.
    public func importPackage<Message: AgentSessionMessage, Totals: AgentSessionUsageTotals>(
        at url: URL,
        into sessions: AgentSessionStore<Message, Totals>,
        like session: AgentSessionRecord<Message, Totals>,
        workspaceID: String,
        root: URL
    ) async {
        isBusy = true
        message = nil
        error = nil
        defer { isBusy = false }
        do {
            let data = try Data(contentsOf: url)
            let package = try RightKitSessionPackageImporter.decode(data)
            let newSessionId = UUID().uuidString
            let storage = storageDirectory(root)

            let events = try Self.prepareEvents(package.events, workspaceRoot: root, labels: configuration.labels)
            try await Self.appendJournal(
                events, storage: storage, sessionId: newSessionId, journal: journal, labels: configuration.labels
            )

            let importedTitle = configuration.labels.importedTitle(
                title(fromFileName: url.deletingPathExtension().lastPathComponent)
            )
            sessions.restore(AgentSessionRecord<Message, Totals>(
                id: newSessionId,
                title: importedTitle,
                workspaceId: workspaceID,
                providerAccountId: session.providerAccountId,
                model: session.model,
                permissionMode: session.permissionMode,
                reasoningEffort: session.reasoningEffort
            ))
            message = configuration.labels.imported(package.events.count, importedTitle)
        } catch {
            self.error = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        }
    }

    /// Takes a file importer's answer, holding security-scoped access for as long as the import runs.
    public func importPicked<Message: AgentSessionMessage, Totals: AgentSessionUsageTotals>(
        _ result: Result<URL, any Error>,
        into sessions: AgentSessionStore<Message, Totals>,
        like session: AgentSessionRecord<Message, Totals>,
        workspaceID: String,
        root: URL
    ) {
        switch result {
        case .success(let url):
            let scoped = url.startAccessingSecurityScopedResource()
            Task {
                await importPackage(at: url, into: sessions, like: session, workspaceID: workspaceID, root: root)
                if scoped { url.stopAccessingSecurityScopedResource() }
            }
        case .failure(let failure):
            error = failure.localizedDescription
        }
    }

    private struct PreparedEvent: Sendable {
        let nonce: String
        let kindJSON: String
    }

    private static func prepareEvents(
        _ events: [RightKitPackagedJournalEvent], workspaceRoot: URL, labels: AgentSessionPackageLabels
    ) throws -> [PreparedEvent] {
        var prepared: [PreparedEvent] = []
        for event in events {
            let nonce = try PackageSanitizer.identifier(event.nonce, labels: labels)
            guard let kind = try PackageSanitizer.sanitize(
                event.kind, key: nil, workspaceRoot: workspaceRoot, inAttachment: false, labels: labels
            ) else {
                throw PackageFailure(labels.emptyEvent(event.sequence))
            }
            let kindData = try JSONEncoder().encode(kind)
            guard let kindJSON = String(data: kindData, encoding: .utf8) else {
                throw PackageFailure(labels.eventNotUTF8(event.sequence))
            }
            prepared.append(PreparedEvent(nonce: nonce, kindJSON: kindJSON))
        }
        return prepared
    }

    private static func appendJournal(
        _ events: [PreparedEvent], storage: String, sessionId: String,
        journal: AgentSessionPackageJournal, labels: AgentSessionPackageLabels
    ) async throws {
        try await Task.detached(priority: .userInitiated) {
            guard storage.withCString({ s in
                sessionId.withCString { journal.repair(s, $0) }
            }) == 0 else {
                throw PackageFailure(labels.journalUnavailable)
            }
            for (index, item) in events.enumerated() {
                let sequence = storage.withCString { s in
                    sessionId.withCString { id in
                        item.nonce.withCString { nonceText in
                            item.kindJSON.withCString { kindText in
                                journal.append(s, id, nonceText, kindText)
                            }
                        }
                    }
                }
                guard sequence >= 1 else {
                    throw PackageFailure(labels.appendFailed(index + 1, events.count))
                }
            }
        }.value
    }
}

private struct PackageFailure: LocalizedError {
    let value: String
    init(_ value: String) { self.value = value }
    var errorDescription: String? { value }
}

private enum PackageSanitizer {
    static func identifier(_ raw: String, labels: AgentSessionPackageLabels) throws -> String {
        let bad = raw.isEmpty || raw.count > 200 || raw.contains("/") || raw.contains("\\")
            || raw.contains("..") || raw.contains("\0") || raw.hasPrefix("~")
        if bad { throw PackageFailure(labels.unsafeIdentifier) }
        return raw
    }

    private static func isPathKey(_ key: String) -> Bool {
        let lowered = key.lowercased()
        return ["path", "file", "uri", "url", "dir"].contains { lowered.contains($0) }
    }

    private static func isUnsafePath(_ raw: String) -> Bool {
        if raw.hasPrefix("/") || raw.hasPrefix("~") || raw.contains("\0") { return true }
        return raw.split(whereSeparator: { $0 == "/" || $0 == "\\" }).contains("..")
    }

    private static func isInside(_ raw: String, root: URL) -> Bool {
        guard !isUnsafePath(raw) else { return false }
        let base = root.standardizedFileURL.path
        let resolved = URL(fileURLWithPath: raw, relativeTo: root).standardizedFileURL.path
        return resolved.hasPrefix(base + "/")
    }

    static func sanitize(
        _ value: RightKitJSONValue,
        key: String?,
        workspaceRoot: URL,
        inAttachment: Bool,
        labels: AgentSessionPackageLabels
    ) throws -> RightKitJSONValue? {
        let attachment = inAttachment || (key?.lowercased().contains("attachment") ?? false)
        switch value {
        case .string(let text):
            if attachment { return isInside(text, root: workspaceRoot) ? value : nil }
            if let key {
                if key == "id" || key.hasSuffix("Id") || key == "nonce" { _ = try identifier(text, labels: labels) }
                if isPathKey(key), isUnsafePath(text) {
                    throw PackageFailure(labels.pathOutsideWorkspace)
                }
            }
            return value
        case .object(let object):
            var result: [String: RightKitJSONValue] = [:]
            for (childKey, child) in object {
                if let cleaned = try sanitize(
                    child, key: childKey, workspaceRoot: workspaceRoot, inAttachment: attachment, labels: labels
                ) {
                    result[childKey] = cleaned
                }
            }
            return .object(result)
        case .array(let items):
            return .array(try items.compactMap {
                try sanitize($0, key: key, workspaceRoot: workspaceRoot, inAttachment: attachment, labels: labels)
            })
        default:
            return value
        }
    }
}
#endif
