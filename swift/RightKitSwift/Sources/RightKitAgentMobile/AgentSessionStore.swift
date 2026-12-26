#if !os(watchOS)
import Foundation
import Observation

/// A transcript row as the session store sees it; the host owns the model.
public protocol AgentSessionMessage: Codable, Equatable, Sendable, Identifiable where ID == String {
    /// The row's text when the person wrote it; it titles an untitled session.
    var userText: String? { get }
}

/// Token and cost totals as the session store sees them.
public protocol AgentSessionUsageTotals: Codable, Equatable, Sendable {
    var isEmpty: Bool { get }
}

public struct QueuedInstruction: Codable, Identifiable, Equatable, Sendable {
    public enum Stage: String, Codable, Sendable {
        case steer, engine, returning
    }

    public var id: UUID = UUID()
    public var text: String
    public var stage: Stage?
    public init(text: String) { self.text = text }

    public init(text: String, stage: Stage) {
        self.text = text
        self.stage = stage
    }

    public var isWaiting: Bool { stage == nil || stage == .steer }
    public var messageID: String { "queued-\(id.uuidString)" }
}

public struct AgentSessionUsage<Totals: AgentSessionUsageTotals>: Codable, Equatable, Sendable {
    public var totals: Totals
    public var providerLabel: String

    public init(totals: Totals, providerLabel: String) {
        self.totals = totals
        self.providerLabel = providerLabel
    }
}

public struct AgentSessionRecord<Message: AgentSessionMessage, Totals: AgentSessionUsageTotals>: Codable, Identifiable, Equatable, Sendable {
    public var id: String
    public var title: String
    public var workspaceId: String
    public var providerAccountId: String
    public var model: String
    public var createdAt: Date
    public var updatedAt: Date
    public var checkpointJson: String?
    public var messages: [Message]
    public var archived: Bool
    public var favorite: Bool
    public var permissionMode: String?
    public var reasoningEffort: String?
    public var parentSessionId: String?
    public var pendingInstructions: [QueuedInstruction]?
    public var usage: AgentSessionUsage<Totals>?

    public init(
        id: String = UUID().uuidString,
        title: String,
        workspaceId: String,
        providerAccountId: String,
        model: String,
        createdAt: Date = Date(),
        updatedAt: Date = Date(),
        checkpointJson: String? = nil,
        messages: [Message] = [],
        archived: Bool = false,
        favorite: Bool = false,
        permissionMode: String? = nil,
        reasoningEffort: String? = nil,
        parentSessionId: String? = nil
    ) {
        self.id = id
        self.title = title
        self.workspaceId = workspaceId
        self.providerAccountId = providerAccountId
        self.model = model
        self.createdAt = createdAt
        self.updatedAt = updatedAt
        self.checkpointJson = checkpointJson
        self.messages = messages
        self.archived = archived
        self.favorite = favorite
        self.permissionMode = permissionMode
        self.reasoningEffort = reasoningEffort
        self.parentSessionId = parentSessionId
    }
}

/// The words the session store writes or reports; the host supplies them.
public struct AgentSessionStoreLabels: Sendable {
    public var untitled: String
    public var newerVersion: String
    public var unreadable: @Sendable (String) -> String
    public var backupFailed: @Sendable (String) -> String
    public var saveFailed: @Sendable (String) -> String

    public init(
        untitled: String,
        newerVersion: String,
        unreadable: @escaping @Sendable (String) -> String,
        backupFailed: @escaping @Sendable (String) -> String,
        saveFailed: @escaping @Sendable (String) -> String
    ) {
        self.untitled = untitled
        self.newerVersion = newerVersion
        self.unreadable = unreadable
        self.backupFailed = backupFailed
        self.saveFailed = saveFailed
    }
}

@MainActor
@Observable
public final class AgentSessionStore<Message: AgentSessionMessage, Totals: AgentSessionUsageTotals> {
    public typealias Record = AgentSessionRecord<Message, Totals>

    public private(set) var sessions: [Record] = []
    public private(set) var lastError: String?

    private struct Envelope: Codable {
        var version: Int
        var sessions: [Record]
        static var currentVersion: Int { 2 }
    }

    private struct VersionProbe: Decodable {
        var version: Int
    }

    private let fileURL: URL
    private let labels: AgentSessionStoreLabels
    private var readOnlyBecauseNewer = false

    public init(labels: AgentSessionStoreLabels, fileURL: URL? = nil) {
        let support = FileManager.default.urls(
            for: .applicationSupportDirectory,
            in: .userDomainMask
        )[0]
        self.labels = labels
        self.fileURL = fileURL ?? support
            .appendingPathComponent("LocalSessions", isDirectory: true)
            .appendingPathComponent("sessions.json")
        load()
    }

    public var activeSessions: [Record] {
        sessions
            .filter { !$0.archived }
            .sorted {
                if $0.favorite != $1.favorite { return $0.favorite }
                return $0.updatedAt > $1.updatedAt
            }
    }

    @discardableResult
    public func create(
        workspaceId: String,
        providerAccountId: String,
        model: String,
        permissionMode: String = AgentPermissionMode.standard.rawValue,
        reasoningEffort: String? = nil
    ) -> Record {
        let record = Record(
            title: labels.untitled,
            workspaceId: workspaceId,
            providerAccountId: providerAccountId,
            model: model,
            permissionMode: permissionMode,
            reasoningEffort: reasoningEffort
        )
        sessions.append(record)
        persist()
        return record
    }

    public func record(id: String) -> Record? {
        sessions.first { $0.id == id }
    }

    public func deliverInstructions(id: String, delivered: Set<UUID>, messages: [Message]) {
        guard let index = sessions.firstIndex(where: { $0.id == id }) else { return }
        sessions[index].messages = messages
        sessions[index].pendingInstructions?.removeAll { delivered.contains($0.id) }
        persist()
    }

    public func checkpoint(
        id: String,
        checkpointJson: String?,
        messages: [Message]
    ) {
        guard let index = sessions.firstIndex(where: { $0.id == id }) else { return }
        sessions[index].checkpointJson = checkpointJson
        sessions[index].messages = messages
        sessions[index].updatedAt = Date()
        if sessions[index].title == labels.untitled,
           let first = messages.lazy.compactMap(\.userText).first {
            sessions[index].title = String(first.prefix(64))
        }
        persist()
    }

    public func updateConfiguration(id: String, accountID: String, model: String,
                                    permissionMode: String, reasoningEffort: String?) {
        guard let index = sessions.firstIndex(where: { $0.id == id }) else { return }
        sessions[index].providerAccountId = accountID
        sessions[index].model = model
        sessions[index].permissionMode = permissionMode
        sessions[index].reasoningEffort = reasoningEffort
        sessions[index].updatedAt = Date()
        persist()
    }

    public func saveQueue(id: String, instructions: [QueuedInstruction]) {
        guard let index = sessions.firstIndex(where: { $0.id == id }) else { return }
        sessions[index].pendingInstructions = instructions
        persist()
    }

    public func recordUsage(id: String, totals: Totals, providerLabel: String) {
        guard !totals.isEmpty, let index = sessions.firstIndex(where: { $0.id == id }) else { return }
        let usage = AgentSessionUsage(totals: totals, providerLabel: providerLabel)
        guard sessions[index].usage != usage else { return }
        sessions[index].usage = usage
        persist()
    }

    public func rename(id: String, title: String) {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              let index = sessions.firstIndex(where: { $0.id == id }) else { return }
        sessions[index].title = String(trimmed.prefix(100))
        sessions[index].updatedAt = Date()
        persist()
    }

    public func setArchived(id: String, archived: Bool) {
        guard let index = sessions.firstIndex(where: { $0.id == id }) else { return }
        sessions[index].archived = archived
        sessions[index].updatedAt = Date()
        persist()
    }

    public func setFavorite(id: String, favorite: Bool) {
        guard let index = sessions.firstIndex(where: { $0.id == id }) else { return }
        sessions[index].favorite = favorite
        sessions[index].updatedAt = Date()
        persist()
    }

    public func delete(id: String) {
        sessions.removeAll { $0.id == id }
        persist()
    }

    public func restore(_ record: Record) {
        guard !sessions.contains(where: { $0.id == record.id }) else { return }
        sessions.append(record)
        persist()
    }

    private var writingOptions: Data.WritingOptions {
        #if os(macOS)
        return [.atomic]
        #else
        return [.atomic, .completeFileProtectionUntilFirstUserAuthentication]
        #endif
    }

    private func load() {
        guard let data = try? Data(contentsOf: fileURL) else { return }
        let decoder = JSONDecoder()
        do {
            if let probe = try? decoder.decode(VersionProbe.self, from: data) {
                if probe.version > Envelope.currentVersion {
                    lastError = labels.newerVersion
                    readOnlyBecauseNewer = true
                    return
                }
                let envelope = try decoder.decode(Envelope.self, from: data)
                sessions = envelope.sessions
                if envelope.version != Envelope.currentVersion { migrateToCurrent(legacyData: data) }
            } else {
                sessions = try decoder.decode([Record].self, from: data)
                migrateToCurrent(legacyData: data)
            }
        } catch {
            lastError = labels.unreadable(error.localizedDescription)
        }
    }

    private func migrateToCurrent(legacyData: Data) {
        let backup = fileURL.deletingLastPathComponent().appendingPathComponent("sessions.v1.bak")
        do {
            try legacyData.write(to: backup, options: writingOptions)
        } catch {
            lastError = labels.backupFailed(error.localizedDescription)
            return
        }
        persist()
    }

    private func persist() {
        guard !readOnlyBecauseNewer else { return }
        do {
            let parent = fileURL.deletingLastPathComponent()
            try FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
            let data = try JSONEncoder().encode(Envelope(version: Envelope.currentVersion, sessions: sessions))
            try data.write(to: fileURL, options: writingOptions)
            lastError = nil
        } catch {
            lastError = labels.saveFailed(error.localizedDescription)
        }
    }
}
#endif
