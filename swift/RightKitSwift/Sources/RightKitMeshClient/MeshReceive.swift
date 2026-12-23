import Foundation

extension MeshChatClient {
    public func receivedItems(peer: Peer) async throws -> [ReceivedItem] {
        let list: ReceiveList
        do {
            list = try await call(peer, "receive.list", params: [:], timeout: 20)
        } catch let error as ChatError where Self.receiveIsOff(error) {
            return []
        }
        return list.items.compactMap { row in
            guard let kind = ReceivedItem.Kind(rawValue: row.kind) else { return nil }
            return ReceivedItem(
                id: row.id, kind: kind, name: row.name ?? "", mime: row.mime ?? "", size: row.size,
                sender: row.sender ?? "",
                created: Date(timeIntervalSince1970: Double(row.createdMs ?? 0) / 1000),
                expires: Date(timeIntervalSince1970: Double(row.expiresMs ?? 0) / 1000)
            )
        }
    }

    public func takeReceived(peer: Peer, item: ReceivedItem, into file: URL) async throws {
        let part = file.appendingPathExtension("part")
        try? FileManager.default.removeItem(at: part)
        guard FileManager.default.createFile(atPath: part.path, contents: nil) else {
            throw ChatError(code: "write_failed", message: configuration.wording.receiveWriteFailed, retryable: true)
        }
        let handle = try FileHandle(forWritingTo: part)
        do {
            var offset: UInt64 = 0
            var chunks = 0
            while true {
                try Task.checkCancellation()
                let piece = try await chunk(peer, item.id, offset: offset)
                if let text = piece.text {
                    try handle.write(contentsOf: Data(text.utf8))
                    break
                }
                guard let encoded = piece.data, let data = Data(base64Encoded: encoded) else {
                    throw ChatError(code: "malformed", message: configuration.wording.receiveUnreadable, retryable: false)
                }
                try handle.write(contentsOf: data)
                offset += UInt64(data.count)
                chunks += 1
                if piece.done { break }
                guard !data.isEmpty, offset < item.size, chunks < 200 else {
                    throw ChatError(code: "malformed", message: configuration.wording.didNotArriveWhole, retryable: true)
                }
            }
            try handle.close()
            if item.kind != .text {
                let stored = (try? FileManager.default.attributesOfItem(atPath: part.path)[.size] as? UInt64) ?? 0
                guard stored == item.size else {
                    throw ChatError(code: "malformed", message: configuration.wording.didNotArriveWhole, retryable: true)
                }
            }
            try? FileManager.default.removeItem(at: file)
            try FileManager.default.moveItem(at: part, to: file)
        } catch {
            try? handle.close()
            try? FileManager.default.removeItem(at: part)
            throw error
        }
    }

    public func acknowledgeReceived(peer: Peer, item: ReceivedItem) async throws {
        let _: Acked = try await call(peer, "receive.ack", params: ["id": item.id], timeout: 20)
    }

    private func chunk(_ peer: Peer, _ id: String, offset: UInt64) async throws -> ReceiveChunk {
        var attempt = 0
        while true {
            do {
                return try await call(peer, "receive.take", params: ["id": id, "offset": offset], timeout: 60)
            } catch let error as ChatError where error.retryable && attempt < 3 {
                attempt += 1
            } catch let error as ChatError {
                throw error
            } catch where attempt < 3 {
                attempt += 1
            }
            try Task.checkCancellation()
            try await Task.sleep(for: .seconds(Double(attempt)))
        }
    }

    static func receiveIsOff(_ error: ChatError) -> Bool {
        ["unknown_method", "phone_receive_off", "phone_off"].contains(error.code)
    }
}

private struct ReceiveList: Decodable {
    struct Row: Decodable {
        let id: String
        let kind: String
        let name: String?
        let mime: String?
        let size: UInt64
        let sender: String?
        let createdMs: Double?
        let expiresMs: Double?
    }
    let items: [Row]
}

private struct ReceiveChunk: Decodable {
    let text: String?
    let data: String?
    let done: Bool
}

private struct Acked: Decodable { let acked: Bool? }

/// On-disk store of received items under one root folder that the host chooses.
/// Each item sits in `<root>/<peer>/<item>/` with its file and an `item.json` record.
public struct ReceivedStore: Sendable {
    public static let maxAge: TimeInterval = 24 * 60 * 60

    private let location: URL

    /// - Parameter location: the root folder. It is created, and kept out of backups, each time the store is used.
    public init(location: URL) {
        self.location = location
    }

    private var root: URL {
        var url = location
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
        return url
    }

    private static func component(_ raw: String) -> String? {
        guard !raw.isEmpty, raw.utf8.count <= 64,
              raw.unicodeScalars.allSatisfy({ $0.isASCII && (CharacterSet.alphanumerics.contains($0) || $0 == "-" || $0 == "_") })
        else { return nil }
        return raw
    }

    public static func safeName(_ item: ReceivedItem) -> String {
        if item.kind == .text { return "text.txt" }
        let last = item.name.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? ""
        let cleaned = String(last.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) && $0 != ":" })
            .trimmingCharacters(in: CharacterSet(charactersIn: ". ").union(.whitespacesAndNewlines))
        return cleaned.isEmpty ? "item" : String(cleaned.prefix(120))
    }

    private func itemFolder(peerID: String, itemID: String) -> URL? {
        guard let peer = Self.component(peerID), let item = Self.component(itemID) else { return nil }
        return root.appendingPathComponent(peer, isDirectory: true).appendingPathComponent(item, isDirectory: true)
    }

    private static let metaName = "item.json"

    public func has(peerID: String, itemID: String) -> Bool {
        guard let folder = itemFolder(peerID: peerID, itemID: itemID) else { return false }
        return FileManager.default.fileExists(atPath: folder.appendingPathComponent(Self.metaName).path)
    }

    public func destination(peerID: String, item: ReceivedItem) -> URL? {
        guard let folder = itemFolder(peerID: peerID, itemID: item.id) else { return nil }
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder.appendingPathComponent(Self.safeName(item))
    }

    public func commit(peerID: String, item: ReceivedItem) throws {
        guard let folder = itemFolder(peerID: peerID, itemID: item.id) else { return }
        let data = try JSONEncoder().encode(item)
        try data.write(to: folder.appendingPathComponent(Self.metaName), options: [.atomic, .completeFileProtection])
    }

    public func entries(peerID: String) -> [ReceivedEntry] {
        guard let peer = Self.component(peerID) else { return [] }
        let dir = root.appendingPathComponent(peer, isDirectory: true)
        let folders = (try? FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)) ?? []
        var out: [ReceivedEntry] = []
        for folder in folders {
            guard let data = try? Data(contentsOf: folder.appendingPathComponent(Self.metaName)),
                  let item = try? JSONDecoder().decode(ReceivedItem.self, from: data),
                  Self.component(item.id) == folder.lastPathComponent,
                  Date.now.timeIntervalSince(item.created) < Self.maxAge
            else {
                try? FileManager.default.removeItem(at: folder)
                continue
            }
            let file = folder.appendingPathComponent(Self.safeName(item))
            guard FileManager.default.fileExists(atPath: file.path) else {
                try? FileManager.default.removeItem(at: folder)
                continue
            }
            let text = item.kind == .text ? (try? String(contentsOf: file, encoding: .utf8)) : nil
            out.append(ReceivedEntry(item: item, file: file, text: text))
        }
        return out.sorted { $0.item.created > $1.item.created }
    }

    public func remove(peerID: String, itemID: String) {
        guard let folder = itemFolder(peerID: peerID, itemID: itemID) else { return }
        try? FileManager.default.removeItem(at: folder)
    }

    public func removeAll(peerID: String) {
        guard let peer = Self.component(peerID) else { return }
        try? FileManager.default.removeItem(at: root.appendingPathComponent(peer, isDirectory: true))
    }
}
