#if canImport(Network) && canImport(Security) && canImport(CryptoKit)
import Foundation
import Network

public enum PeerItem: Sendable {
    case file(URL)
    case text(String)
}

public enum PeerSendResult: Equatable, Sendable {
    case sent
    case declined
}

public enum PeerSendError: Error, Equatable, Sendable {
    /// The receiver answered with this HTTP status.
    case status(Int)
    case unreadable(String)
}

/// Sends files or text to a discovered peer that is in the trust store.
public final class PeerSender: @unchecked Sendable {
    private let identity: PeerIdentity
    private let trust: PeerTrustStore
    private let info: PeerDeviceInfo
    private let queue = DispatchQueue(label: "rightkit.send.client")

    public init(identity: PeerIdentity, trust: PeerTrustStore, info: PeerDeviceInfo) {
        self.identity = identity
        self.trust = trust
        var info = info
        info.fingerprint = identity.fingerprint
        self.info = info
    }

    /// `clipboard` asks the receiver to put a text on its clipboard.
    public func send(_ items: [PeerItem], to endpoint: NWEndpoint, clipboard: Bool = false) async throws -> PeerSendResult {
        var files: [String: PeerFileMeta] = [:]
        var sources: [String: URL] = [:]
        for item in items {
            let id = UUID().uuidString
            switch item {
            case .text(let text):
                files[id] = PeerFileMeta(id: id, fileName: "\(id).txt", size: Int64(text.utf8.count), fileType: "text/plain", preview: text)
            case .file(let url):
                guard let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize else {
                    throw PeerSendError.unreadable(url.lastPathComponent)
                }
                files[id] = PeerFileMeta(id: id, fileName: url.lastPathComponent, size: Int64(size), fileType: "application/octet-stream", preview: nil)
                sources[id] = url
            }
        }
        let request = PeerPrepareRequest(info: info, files: files, pulse: clipboard ? PeerExtra(clipboard: true) : nil)
        // The receiver's owner answers in their own time.
        let prepared = try await post("\(peerAPI)/prepare-upload", to: endpoint, body: JSONEncoder().encode(request), wait: 190)
        switch prepared.status {
        case 204: return .sent
        case 403: return .declined
        case 200: break
        default: throw PeerSendError.status(prepared.status)
        }
        let session = try JSONDecoder().decode(PeerPrepareResponse.self, from: prepared.body)
        for (id, token) in session.files {
            guard let url = sources[id], let meta = files[id] else { continue }
            try await upload(url, size: meta.size, to: endpoint,
                             target: "\(peerAPI)/upload?sessionId=\(Self.encoded(session.sessionId))&fileId=\(Self.encoded(id))&token=\(Self.encoded(token))")
        }
        return .sent
    }

    private static func encoded(_ value: String) -> String {
        value.addingPercentEncoding(withAllowedCharacters: CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_.~"))) ?? value
    }

    private func open(_ endpoint: NWEndpoint) -> PeerWire {
        let connection = PeerConnector.connect(to: endpoint, identity: identity.identity, trust: trust, queue: queue)
        return PeerWire(connection: connection, queue: queue)
    }

    private static func head(_ target: String, type: String, length: Int64) -> Data {
        Data("POST \(target) HTTP/1.1\r\nHost: peer\r\nConnection: close\r\nContent-Type: \(type)\r\nContent-Length: \(length)\r\n\r\n".utf8)
    }

    private func answer(_ wire: PeerWire, wait: TimeInterval) async throws -> (status: Int, body: Data) {
        let head = try await wire.readHead(timeout: wait)
        guard let status = Int(head.start[1]) else { throw PeerWireError.malformed }
        return (status, try await wire.body(head.headers, limit: 1024 * 1024))
    }

    private func post(_ target: String, to endpoint: NWEndpoint, body: Data, wait: TimeInterval) async throws -> (status: Int, body: Data) {
        let wire = open(endpoint)
        defer { wire.close() }
        try await wire.send(Self.head(target, type: "application/json", length: Int64(body.count)) + body)
        return try await answer(wire, wait: wait)
    }

    private func upload(_ url: URL, size: Int64, to endpoint: NWEndpoint, target: String) async throws {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let wire = open(endpoint)
        defer { wire.close() }
        try await wire.send(Self.head(target, type: "application/octet-stream", length: size))
        var left = size
        while left > 0 {
            guard let part = try handle.read(upToCount: Int(min(left, Int64(peerChunk)))), !part.isEmpty else {
                throw PeerSendError.unreadable(url.lastPathComponent)
            }
            try await wire.send(part)
            left -= Int64(part.count)
        }
        let status = try await answer(wire, wait: 30).status
        guard status == 200 else { throw PeerSendError.status(status) }
    }
}
#endif
