import CryptoKit
import Foundation
import os
import RightKitFS

public struct ComposerDraftScope: Hashable, Sendable {
    public let daemonID: String
    public let sessionID: String

    public init(daemonID: String, sessionID: String) {
        self.daemonID = daemonID.trimmingCharacters(in: .whitespacesAndNewlines)
        self.sessionID = sessionID.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

public protocol ComposerDraftPersisting: Sendable {
    func load(scope: ComposerDraftScope) -> String?
    func save(_ text: String, scope: ComposerDraftScope)
    func remove(scope: ComposerDraftScope)
}

public struct FileComposerDraftPersistence: ComposerDraftPersisting {
    static let directory = "ComposerDrafts"
    private let log: Logger

    private let root: RightKitAppRoot?
    private let legacyDirectory: URL?

    /// - Parameters:
    ///   - root: where drafts are written, under `ComposerDrafts/`.
    ///   - legacyDirectory: an earlier drafts directory to move files out of.
    public init(root: RightKitAppRoot?, legacyDirectory: URL?, logSubsystem: String = "RightKit") {
        self.root = root
        self.legacyDirectory = legacyDirectory
        log = Logger(subsystem: logSubsystem, category: "composer-draft")
        migrateLegacyDrafts()
    }

    public func load(scope: ComposerDraftScope) -> String? {
        if let root, let fileURL = try? root.path(Self.relativePath(for: scope)),
           let data = try? Data(contentsOf: fileURL) {
            return String(data: data, encoding: .utf8)
        }
        guard let url = legacyURL(for: scope), let data = try? Data(contentsOf: url) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    public func save(_ text: String, scope: ComposerDraftScope) {
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            remove(scope: scope)
            return
        }
        guard let root else { return }
        do {
            try root.atomicWrite(Data(text.utf8), to: Self.relativePath(for: scope))
        } catch {
            log.error("composer_draft_write_failed")
            return
        }
        if let legacy = legacyURL(for: scope) { try? FileManager.default.removeItem(at: legacy) }
    }

    public func remove(scope: ComposerDraftScope) {
        if let root, let fileURL = try? root.path(Self.relativePath(for: scope)) {
            try? FileManager.default.removeItem(at: fileURL)
        }
        if let legacy = legacyURL(for: scope) { try? FileManager.default.removeItem(at: legacy) }
    }

    @discardableResult
    public func migrateLegacyDrafts() -> Int {
        guard let root, let legacyDirectory,
              let names = try? FileManager.default.contentsOfDirectory(atPath: legacyDirectory.path)
        else { return 0 }
        var moved = 0
        for name in names where name.hasSuffix(".draft") {
            let rel = "\(Self.directory)/\(name)"
            let legacy = legacyDirectory.appendingPathComponent(name, isDirectory: false)
            let target = try? root.path(rel)
            guard !(target.map { FileManager.default.fileExists(atPath: $0.path) } ?? false),
                  let data = try? Data(contentsOf: legacy) else { continue }
            do { try root.atomicWrite(data, to: rel) } catch { continue }
            guard let written = try? root.path(rel), (try? Data(contentsOf: written)) == data else { continue }
            if (try? FileManager.default.removeItem(at: legacy)) != nil { moved += 1 }
        }
        return moved
    }

    private static func digestName(for scope: ComposerDraftScope) -> String {
        let identity = Data("\(scope.daemonID)\u{0}\(scope.sessionID)".utf8)
        let digest = SHA256.hash(data: identity).map { String(format: "%02x", $0) }.joined()
        return "\(digest).draft"
    }

    private static func relativePath(for scope: ComposerDraftScope) -> String {
        "\(directory)/\(digestName(for: scope))"
    }

    private func legacyURL(for scope: ComposerDraftScope) -> URL? {
        legacyDirectory?.appendingPathComponent(Self.digestName(for: scope), isDirectory: false)
    }
}

public struct ComposerDraftStore: Sendable {
    private let persistence: any ComposerDraftPersisting

    public init(persistence: any ComposerDraftPersisting) {
        self.persistence = persistence
    }

    public func load(scope: ComposerDraftScope) -> String {
        persistence.load(scope: scope) ?? ""
    }

    public func save(_ text: String, scope: ComposerDraftScope) {
        if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            persistence.remove(scope: scope)
        } else {
            persistence.save(text, scope: scope)
        }
    }

    public func remove(scope: ComposerDraftScope) {
        persistence.remove(scope: scope)
    }

    public static func removeDefaultsDrafts(keyPrefix: String, defaults: UserDefaults = .standard) {
        for key in defaults.dictionaryRepresentation().keys where key.hasPrefix(keyPrefix) {
            defaults.removeObject(forKey: key)
        }
    }
}
