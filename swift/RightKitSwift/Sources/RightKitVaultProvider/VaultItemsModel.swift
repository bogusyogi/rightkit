#if canImport(Observation) && canImport(AuthenticationServices) && !os(watchOS)
import Foundation
import Observation

// The typed side of `rkvp_vault_items`. The rules are the core's (`rightkit-vault-provider`'s `items`); this passes
// requests on and holds the answers.

public struct VaultItemsPage: Decodable, Sendable, Equatable {
    public struct Tab: Decodable, Sendable, Equatable {
        public let kind: String?
        public let count: Int
    }
    public struct Folder: Decodable, Sendable, Equatable {
        public let id: String
        public let name: String
        public let count: Int
    }
    public struct Row: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        public let kind: String
        public let title: String
        public let username: String?
        public let origin: String?
        public let collection: String
        public let updatedAt: UInt64
        public let favorite: Bool?
        enum CodingKeys: String, CodingKey {
            case id, kind, title, username, origin, collection, favorite
            case updatedAt = "updated_at"
        }
    }
    public let total: Int
    public let trashed: Int
    public let tabs: [Tab]
    public let folders: [Folder]
    public let rows: [Row]
    public let more: Int
}

public struct VaultItemDetail: Decodable, Sendable, Equatable, Identifiable {
    public struct Field: Decodable, Sendable, Equatable {
        public let name: String
        public let label: String?
        public let value: String
    }
    public struct Secret: Decodable, Sendable, Equatable {
        public let name: String
        public let label: String?
        public let revealable: Bool
    }
    public let id: String
    /// The record type (`VaultItemForm.template`); empty for one this version does not know.
    public let template: String
    public let title: String
    public let kind: String
    public let username: String?
    public let origins: [String]
    public let folder: String
    public let updatedAt: UInt64
    public let editable: Bool
    public let fields: [Field]
    public let secrets: [Secret]
    public let favorite: Bool?
    enum CodingKeys: String, CodingKey {
        case id, template, title, kind, username, origins, folder, editable, fields, secrets, favorite
        case updatedAt = "updated_at"
    }
}

public struct VaultItemForm: Decodable, Sendable, Equatable {
    public struct Field: Decodable, Sendable, Equatable {
        public let name: String
        public let label: String?
        public let input: String
        public let secret: Bool
        public let required: Bool
        public let generate: String?
    }
    public let template: String
    public let kind: String
    public let username: Bool
    public let websites: Bool
    public let addresses: Bool
    public let customFields: Bool
    public let editable: Bool
    public let fields: [Field]
    enum CodingKeys: String, CodingKey {
        case template, kind, username, websites, addresses, editable, fields
        case customFields = "custom_fields"
    }
}

/// An item to save. On an edit a stored secret that is not in `secrets` stays; an empty one removes it.
public struct VaultItemDraft: Encodable, Sendable {
    public var id: String?
    public var collection: String?
    public var kind: String
    /// The record type of a new item; an item keeps its type.
    public var template: String?
    public var title: String
    public var username: String?
    public var origins: [String]
    public var fields: [String: String]
    public var secrets: [String: String]
    /// nil keeps what the item has.
    public var favorite: Bool?

    public init(id: String? = nil, collection: String? = nil, kind: String, template: String? = nil,
                title: String, username: String? = nil, origins: [String] = [], fields: [String: String] = [:],
                secrets: [String: String] = [:], favorite: Bool? = nil) {
        self.id = id
        self.collection = collection
        self.kind = kind
        self.template = template
        self.title = title
        self.username = username
        self.origins = origins
        self.fields = fields
        self.secrets = secrets
        self.favorite = favorite
    }
}

public struct VaultTrashList: Decodable, Sendable, Equatable {
    public struct Row: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        public let kind: String
        public let title: String
        public let username: String?
        public let origin: String?
        public let trashedAt: UInt64
        public let daysLeft: UInt64
        enum CodingKeys: String, CodingKey {
            case id, kind, title, username, origin
            case trashedAt = "trashed_at"
            case daysLeft = "days_left"
        }
    }
    public let retentionDays: UInt64
    public let rows: [Row]
    enum CodingKeys: String, CodingKey {
        case rows
        case retentionDays = "retention_days"
    }
}

public struct VaultEmptiedTrash: Decodable, Sendable, Equatable {
    public let items: [String]
    public let kept: Int
}

public struct VaultImportPreview: Decodable, Sendable, Equatable {
    public struct Count: Decodable, Sendable, Equatable {
        public let kind: String
        public let count: Int
    }
    public let counts: [Count]
    /// What the export holds that was left out. No secret values.
    public let notes: [String]?
    public let alreadyPresent: Int
    public let otherContent: Int
    public let unreadable: Int
    public let failed: Int
    enum CodingKeys: String, CodingKey {
        case counts, notes, unreadable, failed
        case alreadyPresent = "already_present"
        case otherContent = "other_content"
    }
}

public struct VaultImportResult: Decodable, Sendable, Equatable {
    public struct Failed: Decodable, Sendable, Equatable {
        public let row: String
        public let reason: String
    }
    public let saved: Int
    public let skipped: Int
    public let failed: [Failed]
    public let rejected: Int
    /// What the export holds that was left out. No secret values.
    public let notes: [String]?
}

public struct VaultPasswordStrength: Decodable, Sendable, Equatable {
    public let score: Int
    public let weak: Bool
    public let reasons: [String]
    public let master: Bool
}

public struct VaultCheckUp: Decodable, Sendable, Equatable {
    public struct Item: Decodable, Sendable, Equatable, Identifiable {
        public let id: String
        public let weak: Bool
        public let reasons: [String]?
        public let reusedGroup: String?
        public let changedAt: UInt64?
        enum CodingKeys: String, CodingKey {
            case id, weak, reasons
            case reusedGroup = "reused_group"
            case changedAt = "changed_at"
        }
    }
    public let items: [Item]
    public let weak: Int
    public let reused: Int
    public let old: Int
}

/// Every item of the unlocked vault for the host app's screens. Revealed values and what was listed are dropped on lock.
/// The vault is read and written off the main actor, one request at a time, in the order asked.
@available(iOS 17.0, macOS 14.0, *)
@MainActor
@Observable
public final class VaultItemsModel<Library: VaultCopyItemLibrary> {
    public private(set) var page: VaultItemsPage?
    public private(set) var detail: VaultItemDetail?
    /// Revealed secrets of `detail`, by field name.
    public private(set) var revealed: [String: String] = [:]

    @ObservationIgnored private let library: Library
    @ObservationIgnored private let vaultURL: URL?
    @ObservationIgnored private let session: VaultSessionLockController
    @ObservationIgnored private var locks = 0
    @ObservationIgnored private var hides = 0
    @ObservationIgnored private var busy = false
    @ObservationIgnored private var waiting: [CheckedContinuation<Void, Never>] = []

    public init(library: Library, vaultURL: URL?, session: VaultSessionLockController) {
        self.library = library
        self.vaultURL = vaultURL
        self.session = session
        session.registerOnLock { [weak self] in
            self?.locks += 1
            self?.page = nil
            self?.detail = nil
            self?.revealed = [:]
        }
    }

    public func browse(text: String = "", kind: String? = nil, folder: String? = nil, offset: Int = 0,
                       limit: Int? = nil, trashed: Bool = false) async throws {
        page = try await ask("browse", BrowseBody(text: text, kind: kind, folder: folder, offset: offset,
                                                  limit: limit, trashed: trashed))
    }

    public func open(_ id: String) async throws {
        hideSecrets()
        detail = nil
        detail = try await ask("item", IDBody(id: id))
    }

    public func reveal(_ field: String) async throws {
        guard let id = detail?.id else { return }
        let before = hides
        let answer: Revealed = try await ask("reveal", RevealBody(id: id, field: field))
        // Another item may have been opened, or the secrets hidden, while this one was read.
        if detail?.id == id, hides == before { revealed[field] = answer.value }
    }

    public func hideSecrets() {
        hides += 1
        revealed = [:]
    }

    public func forms() async throws -> [VaultItemForm] {
        try await ask("forms", NoBody())
    }

    public func form(_ id: String) async throws -> VaultItemForm {
        try await ask("form", IDBody(id: id))
    }

    @discardableResult
    public func save(_ draft: VaultItemDraft) async throws -> String {
        let saved: Saved = try await write("save", SaveBody(draft: draft))
        return saved.id
    }

    public func trash(_ id: String) async throws {
        let _: Saved = try await write("trash", IDBody(id: id))
    }

    public func restore(_ id: String) async throws {
        let _: Saved = try await write("restore", IDBody(id: id))
    }

    /// Only an item that is in the trash.
    public func delete(_ id: String) async throws {
        let _: Saved = try await write("delete", IDBody(id: id))
    }

    public func emptyTrash() async throws -> VaultEmptiedTrash {
        try await write("empty_trash", NoBody())
    }

    /// Deletes for good what has been in the trash long enough. Only after a sync that finished: an item another device
    /// restored is then known here.
    @discardableResult
    public func purgeDue() async throws -> VaultEmptiedTrash {
        try await write("purge_due", NoBody())
    }

    public func trashList() async throws -> VaultTrashList {
        try await ask("trash_list", NoBody())
    }

    public func importPreview(source: String, content: Data) async throws -> VaultImportPreview {
        try await ask("import_preview", ImportBody(source: source, content: content, folder: nil))
    }

    public func importFile(source: String, content: Data, folder: String? = nil) async throws -> VaultImportResult {
        try await write("import", ImportBody(source: source, content: content, folder: folder))
    }

    public func strength(of password: String, about: [String] = []) async throws -> VaultPasswordStrength {
        try await ask("strength", StrengthBody(password: password, about: about))
    }

    public func checkUp() async throws -> VaultCheckUp {
        try await ask("check_up", NoBody())
    }

    private func write<Body: Encodable, Answer: Decodable & Sendable>(_ op: String, _ body: Body) async throws -> Answer {
        // Written is written: a lock that came in between does not make it a failure, or it would be saved twice.
        let answer: Answer = try await run(op, body)
        // The open item may no longer be what is stored.
        hideSecrets()
        detail = nil
        await session.notifyVaultMutated()
        return answer
    }

    private func ask<Body: Encodable, Answer: Decodable & Sendable>(_ op: String, _ body: Body) async throws -> Answer {
        let before = locks
        let answer: Answer = try await run(op, body)
        // A lock that came in between has cleared everything; nothing is put back.
        guard locks == before else { throw ProviderError.needsApp(.notEnrolled) }
        return answer
    }

    private func run<Body: Encodable, Answer: Decodable & Sendable>(_ op: String, _ body: Body) async throws -> Answer {
        guard let vaultURL else { throw ProviderError.failed("Vault container is unavailable.") }
        try library.checkABI()
        let before = locks
        await takeTurn()
        defer { endTurn() }
        // What was asked for before a lock does not run after it, even if the vault was unlocked again.
        guard locks == before else { throw ProviderError.needsApp(.notEnrolled) }
        // Given up while it waited, as each letter of a search is by the next: nothing was asked of the library.
        try Task.checkCancellation()
        let encoder = JSONEncoder()
        encoder.outputFormatting = .withoutEscapingSlashes
        var request = try encoder.encode(ItemsRequest(op: op, body: body))
        defer { request.resetBytes(in: 0..<request.count) }
        // The key is taken only once it is this request's turn, and its copy is zeroed when the call is back.
        return try await session.withActiveRootKey { key in
            try await vaultItemsOffMain(library, path: vaultURL.path, key: key, request: request)
        }
    }

    private func takeTurn() async {
        guard busy else {
            busy = true
            return
        }
        await withCheckedContinuation { waiting.append($0) }
    }

    private func endTurn() {
        if waiting.isEmpty { busy = false } else { waiting.removeFirst().resume() }
    }
}

/// Not isolated to any actor, so the blocking call does not hold the screen. It keeps neither the key nor the request.
private func vaultItemsOffMain<Library: VaultCopyItemLibrary, Answer: Decodable & Sendable>(
    _ library: Library, path: String, key: Data, request: Data) async throws -> Answer {
    try VaultCopyAnswer.decode(Answer.self) {
        try library.vaultItems(path: path, key: key, requestJSON: request)
    }
}

/// The body's members with `op` beside them.
private struct ItemsRequest<Body: Encodable>: Encodable {
    let op: String
    let body: Body
    private enum CodingKeys: String, CodingKey { case op }

    func encode(to encoder: Encoder) throws {
        try body.encode(to: encoder)
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(op, forKey: .op)
    }
}

private struct NoBody: Encodable {}
private struct IDBody: Encodable { let id: String }
private struct RevealBody: Encodable { let id: String; let field: String }
private struct SaveBody: Encodable { let draft: VaultItemDraft }
private struct StrengthBody: Encodable { let password: String; let about: [String] }
private struct BrowseBody: Encodable {
    let text: String
    let kind: String?
    let folder: String?
    let offset: Int
    let limit: Int?
    let trashed: Bool
}
private struct ImportBody: Encodable {
    let source: String
    /// Encoded as base64.
    let content: Data
    let folder: String?
    enum CodingKeys: String, CodingKey {
        case source, folder
        case content = "content_b64"
    }
}
private struct Revealed: Decodable { let value: String }
private struct Saved: Decodable { let id: String }
#endif
