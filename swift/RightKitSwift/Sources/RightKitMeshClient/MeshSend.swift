import Foundation
import RightKitMeshLink

extension MeshChatClient {
    private static let relayCapFallback: UInt64 = 25 * 1024 * 1024
    private static let textMaxBytes = 48 * 1024

    /// Sends text to a computer's text box. Returns the folder the computer saves to, when it reports one.
    public func sendText(_ text: String, to computer: Computer) async throws -> String? {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw ChatError(code: "invalid_request", message: configuration.wording.nothingToSend, retryable: false)
        }
        guard text.utf8.count <= Self.textMaxBytes else {
            throw ChatError(code: "too_large", message: configuration.wording.textTooLong, retryable: false)
        }
        let id = "ios-" + UUID().uuidString.replacingOccurrences(of: "-", with: "")
        let params: [String: Any] = ["text": text, "clientMsgId": id]
        var folder: String?
        if !computer.platform.hasDesktopSections {
            let hello: Hello = try await call(computer, "phone.hello", params: [:], timeout: 30)
            folder = hello.send?.folder
        }
        var attempt = 0
        while true {
            do {
                let _: Delivered = try await call(computer, "send.text", params: params, timeout: 90)
                return folder
            } catch let error as ChatError where error.retryable && error.code != "ask_timeout" && attempt < 2 {
                attempt += 1
                try await Task.sleep(for: .seconds(2))
            }
        }
    }

    /// Sends files or folders to a computer in chunks. `progress` gets a fraction from 0 to 1.
    public func sendFiles(_ urls: [URL], to computer: Computer, progress: @Sendable (Double) -> Void) async throws -> SentFiles {
        var scoped: [URL] = []
        for url in urls where url.startAccessingSecurityScopedResource() { scoped.append(url) }
        defer { for url in scoped { url.stopAccessingSecurityScopedResource() } }

        let entries = try Self.collect(urls)
        guard !entries.isEmpty else {
            throw ChatError(code: "invalid_request", message: configuration.wording.nothingToSend, retryable: false)
        }
        let total = entries.reduce(UInt64(0)) { $0 + $1.size }

        let hello: Hello = try await call(computer, "phone.hello", params: [:], timeout: 30)
        guard hello.methods.contains("send.files.begin"), let limits = hello.send else {
            throw ChatError(code: "unsupported",
                            message: configuration.wording.updateToReceiveFiles,
                            retryable: false)
        }
        guard entries.count <= limits.maxFiles else {
            throw ChatError(code: "too_large", message: configuration.wording.tooManyFiles(limits.maxFiles), retryable: false)
        }
        guard total <= limits.maxBytes else {
            throw ChatError(code: "too_large", message: configuration.wording.tooBigToSendInOneGo, retryable: false)
        }
        let mesh = await link()
        guard let found = try await mesh.peers().first(where: { $0.id == computer.id }) else {
            throw ChatError(code: "not_paired", message: configuration.wording.notPaired, retryable: false)
        }
        let relayCap = limits.relayMaxBytes ?? Self.relayCapFallback
        func overRelay() async -> Bool {
            guard total > relayCap else { return false }
            for await state in mesh.peerState(found) { return state != .direct }
            return true
        }
        if await overRelay() {
            throw ChatError(
                code: "too_big_over_relay",
                message: configuration.wording.tooBigOverRelay,
                retryable: false
            )
        }

        let begun: Begun = try await call(
            computer, "send.files.begin",
            params: ["count": entries.count, "totalBytes": total, "names": entries.prefix(8).map(\.relPath)],
            timeout: 90
        )
        let transfer = begun.transferId
        let chunkBytes = max(16 * 1024, min(begun.chunkBytes, limits.chunkBytes))
        progress(0)

        let started = ContinuousClock.now
        var timing = SendTiming()
        do {
            var done: UInt64 = 0
            var sinceCheck = 0
            for (index, entry) in entries.enumerated() {
                let handle: FileHandle
                do { handle = try FileHandle(forReadingFrom: entry.url) }
                catch { throw ChatError(code: "read_failed", message: configuration.wording.readFailed(entry.relPath), retryable: false) }
                defer { try? handle.close() }
                var offset: UInt64 = 0
                repeat {
                    try Task.checkCancellation()
                    let want = Int(min(UInt64(chunkBytes), entry.size - offset))
                    let data = (try? handle.read(upToCount: want)) ?? Data()
                    guard data.count == want else {
                        throw ChatError(code: "read_failed", message: configuration.wording.changedWhileSending(entry.relPath), retryable: false)
                    }
                    var params: [String: Any] = [
                        "transferId": transfer, "index": index, "offset": offset,
                        "data": data.base64EncodedString(),
                    ]
                    if offset == 0 { params["relPath"] = entry.relPath; params["size"] = entry.size }
                    let called = ContinuousClock.now
                    let _: Chunked = try await chunk(computer, params)
                    timing.chunkCalls += 1
                    timing.chunkBytes += UInt64(data.count)
                    timing.inCalls += ContinuousClock.now - called
                    offset += UInt64(data.count)
                    done += UInt64(data.count)
                    progress(min(0.999, Double(done) / Double(max(total, 1))))
                    sinceCheck += 1
                    if sinceCheck >= 8 {
                        sinceCheck = 0
                        if total > relayCap, await mesh.peerState(found).first(where: { _ in true }) == .relayed {
                            throw ChatError(
                                code: "too_big_over_relay",
                                message: configuration.wording.directDroppedTooBig,
                                retryable: false
                            )
                        }
                    }
                } while offset < entry.size
            }
            let ended: Ended = try await call(computer, "send.files.end", params: ["transferId": transfer], timeout: 60)
            progress(1)
            timing.total = ContinuousClock.now - started
            return SentFiles(count: ended.count ?? ended.saved.count, folder: ended.folder, sample: ended.saved, timing: timing)
        } catch {
            Task { [self] in
                let params: [String: Any] = ["transferId": transfer]
                let _: Cancelled? = try? await call(computer, "send.files.cancel", params: params, timeout: 15)
            }
            throw error
        }
    }

    private func chunk(_ computer: Computer, _ params: [String: Any]) async throws -> Chunked {
        var attempt = 0
        while true {
            do {
                return try await call(computer, "send.files.chunk", params: params, timeout: 60)
            } catch let error as ChatError where error.retryable && attempt < 3 {
                attempt += 1
            } catch let error as MeshLinkError where attempt < 3 && error.code != "not_paired" && error.code != "too_large" {
                attempt += 1
            }
            try Task.checkCancellation()
            try await Task.sleep(for: .seconds(Double(attempt)))
        }
    }

    /// One file to send: where it is, the path it gets on the computer and its size.
    public struct Entry {
        public let url: URL
        public let relPath: String
        public let size: UInt64

        public init(url: URL, relPath: String, size: UInt64) {
            self.url = url
            self.relPath = relPath
            self.size = size
        }
    }

    /// Lists the regular files under the given files and folders, with the paths they get on the computer.
    public static func collect(_ urls: [URL]) throws -> [Entry] {
        var out: [Entry] = []
        let keys: [URLResourceKey] = [.isDirectoryKey, .isRegularFileKey, .fileSizeKey]
        for url in urls {
            let values = try url.resourceValues(forKeys: Set(keys))
            if values.isDirectory == true {
                let root = url.standardizedFileURL
                let rootParts = root.pathComponents
                guard let walker = FileManager.default.enumerator(
                    at: root, includingPropertiesForKeys: keys, options: [.skipsPackageDescendants]
                ) else { continue }
                for case let file as URL in walker {
                    guard file.lastPathComponent != ".DS_Store" else { continue }
                    let info = try file.resourceValues(forKeys: Set(keys))
                    guard info.isRegularFile == true else { continue }
                    let parts = file.standardizedFileURL.pathComponents
                    guard parts.count > rootParts.count, Array(parts.prefix(rootParts.count)) == rootParts else { continue }
                    let inside = parts.dropFirst(rootParts.count)
                    out.append(Entry(
                        url: file,
                        relPath: ([root.lastPathComponent] + inside).joined(separator: "/"),
                        size: UInt64(info.fileSize ?? 0)
                    ))
                }
            } else if values.isRegularFile == true {
                out.append(Entry(url: url, relPath: url.lastPathComponent, size: UInt64(values.fileSize ?? 0)))
            }
        }
        return out
    }
}

private struct Delivered: Decodable { let delivered: Bool? }

private struct Hello: Decodable {
    struct Limits: Decodable {
        let chunkBytes: Int
        let maxBytes: UInt64
        let maxFiles: Int
        let relayMaxBytes: UInt64?
        let folder: String?
    }
    let methods: [String]
    let send: Limits?
}

private struct Begun: Decodable {
    let transferId: String
    let chunkBytes: Int
}

private struct Chunked: Decodable { let written: UInt64? }
private struct Ended: Decodable { let saved: [String]; let count: Int?; let folder: String? }
private struct Cancelled: Decodable { let cancelled: Bool? }
