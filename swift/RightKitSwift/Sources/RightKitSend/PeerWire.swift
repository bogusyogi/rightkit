#if canImport(Network) && canImport(Security) && canImport(CryptoKit)
import Foundation
import Network

/// The LocalSend protocol v2 bodies, as `rightkit-send` reads and writes them.
public struct PeerDeviceInfo: Codable, Equatable, Sendable {
    public var alias: String
    public var version: String
    public var deviceModel: String?
    public var deviceType: String?
    public var fingerprint: String
    public var port: UInt16
    public var `protocol`: String
    public var download: Bool

    public init(alias: String, fingerprint: String, deviceModel: String? = nil, deviceType: String? = "mobile", port: UInt16 = 53317) {
        self.alias = alias
        version = "2.0"
        self.deviceModel = deviceModel
        self.deviceType = deviceType
        self.fingerprint = fingerprint
        self.port = port
        self.protocol = "https"
        download = false
    }
}

public struct PeerFileMeta: Codable, Equatable, Sendable {
    public var id: String
    public var fileName: String
    public var size: Int64
    public var fileType: String
    public var preview: String?
}

struct PeerExtra: Codable {
    var clipboard: Bool
}

struct PeerPrepareRequest: Codable {
    var info: PeerDeviceInfo
    var files: [String: PeerFileMeta]
    var pulse: PeerExtra?
}

struct PeerPrepareResponse: Codable {
    var sessionId: String
    var files: [String: String]
}

let peerAPI = "/api/localsend/v2"
let peerChunk = 64 * 1024

public enum PeerWireError: Error, Equatable, Sendable {
    case closed
    case malformed
    case tooLarge
}

/// One HTTP/1.1 exchange over a pinned connection. A wait that runs out cancels the connection.
final class PeerWire: @unchecked Sendable {
    let connection: NWConnection
    private let queue: DispatchQueue
    private let lock = NSLock()
    private var pending: Set<Int> = []
    private var operations = 0
    private var buffer = Data()

    init(connection: NWConnection, queue: DispatchQueue) {
        self.connection = connection
        self.queue = queue
        connection.stateUpdateHandler = { [weak connection] state in
            if case .waiting = state { connection?.cancel() }
        }
    }

    func close() {
        connection.cancel()
    }

    private func watch(_ timeout: TimeInterval) -> Int {
        let operation = lock.withLock { () -> Int in
            operations += 1
            pending.insert(operations)
            return operations
        }
        queue.asyncAfter(deadline: .now() + timeout) { [weak self] in
            guard let self, self.lock.withLock({ self.pending.contains(operation) }) else { return }
            self.connection.cancel()
        }
        return operation
    }

    private func finished(_ operation: Int) {
        lock.withLock { _ = pending.remove(operation) }
    }

    func send(_ data: Data, timeout: TimeInterval = 30) async throws {
        let operation = watch(timeout)
        defer { finished(operation) }
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            connection.send(content: data, completion: .contentProcessed { error in
                if let error { continuation.resume(throwing: error) } else { continuation.resume() }
            })
        }
    }

    private func receive(timeout: TimeInterval) async throws -> Data {
        let operation = watch(timeout)
        defer { finished(operation) }
        return try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Data, Error>) in
            connection.receive(minimumIncompleteLength: 1, maximumLength: peerChunk) { data, _, _, error in
                if let data, !data.isEmpty {
                    continuation.resume(returning: data)
                } else {
                    continuation.resume(throwing: error.map { $0 as Error } ?? PeerWireError.closed)
                }
            }
        }
    }

    private func line(through mark: String, limit: Int, timeout: TimeInterval) async throws -> String {
        let end = Data(mark.utf8)
        while true {
            if let found = buffer.range(of: end) {
                let text = String(decoding: buffer[buffer.startIndex..<found.lowerBound], as: UTF8.self)
                buffer = Data(buffer[found.upperBound...])
                return text
            }
            guard buffer.count <= limit else { throw PeerWireError.tooLarge }
            buffer.append(try await receive(timeout: timeout))
        }
    }

    /// The start line and the headers, their names lowercased.
    func readHead(timeout: TimeInterval = 30) async throws -> (start: [String], headers: [String: String]) {
        var lines = try await line(through: "\r\n\r\n", limit: peerChunk, timeout: timeout).components(separatedBy: "\r\n")
        let start = lines.removeFirst().split(separator: " ").map(String.init)
        guard start.count >= 2 else { throw PeerWireError.malformed }
        var headers: [String: String] = [:]
        for header in lines {
            guard let colon = header.firstIndex(of: ":") else { continue }
            headers[header[..<colon].lowercased()] = header[header.index(after: colon)...].trimmingCharacters(in: .whitespaces)
        }
        return (start, headers)
    }

    private func read(exactly count: Int, sink: (Data) throws -> Void) async throws {
        var left = count
        while left > 0 {
            if buffer.isEmpty { buffer = try await receive(timeout: 30) }
            let part = Data(buffer.prefix(left))
            buffer = Data(buffer.dropFirst(part.count))
            left -= part.count
            try sink(part)
        }
    }

    /// A Content-Length or chunked body of at most `limit` bytes.
    func readBody(_ headers: [String: String], limit: Int, sink: (Data) throws -> Void) async throws {
        guard headers["transfer-encoding"]?.lowercased().contains("chunked") == true else {
            let length = Int(headers["content-length"] ?? "0") ?? -1
            guard length >= 0 else { throw PeerWireError.malformed }
            guard length <= limit else { throw PeerWireError.tooLarge }
            try await read(exactly: length, sink: sink)
            return
        }
        var total = 0
        while true {
            let size = try await line(through: "\r\n", limit: 1024, timeout: 30)
            guard let count = Int(size.prefix { $0 != ";" }, radix: 16), count >= 0 else { throw PeerWireError.malformed }
            if count == 0 { return }
            guard count <= limit - total else { throw PeerWireError.tooLarge }
            total += count
            try await read(exactly: count, sink: sink)
            _ = try await line(through: "\r\n", limit: 2, timeout: 30)
        }
    }

    func body(_ headers: [String: String], limit: Int) async throws -> Data {
        var body = Data()
        try await readBody(headers, limit: limit) { body.append($0) }
        return body
    }
}
#endif
