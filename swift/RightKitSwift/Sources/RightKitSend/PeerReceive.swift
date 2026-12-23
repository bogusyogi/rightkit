#if canImport(Network) && canImport(Security) && canImport(CryptoKit)
import Foundation
import Network
import Security

/// A request to send to this device, shown to the owner before anything is accepted.
public struct PeerIncoming: Sendable {
    public let from: PeerDeviceInfo
    public let files: [PeerFileMeta]
    public let clipboard: Bool
    /// The text, when the request is a message and not files.
    public let message: String?
}

public enum PeerReceived: Sendable {
    case message(String, clipboard: Bool)
    case file(URL)
}

/// Advertises this device and takes files and text from peers in the trust store.
public final class PeerReceiver: @unchecked Sendable {
    private struct Session {
        let id: String
        let fingerprint: String
        var waiting: [String: (token: String, meta: PeerFileMeta)]
        var activity: Date
    }

    private let identity: PeerIdentity
    private let info: PeerDeviceInfo
    private let directory: URL
    private let advertiser: PeerAdvertiser
    private let approve: @Sendable (PeerIncoming) async -> Bool
    private let deliver: @Sendable (PeerReceived) -> Void
    private let queue = DispatchQueue(label: "rightkit.send.server")
    private let lock = NSLock()
    private var session: Session?
    private var asking = false

    public init(
        identity: PeerIdentity, trust: PeerTrustStore, info: PeerDeviceInfo, directory: URL,
        approve: @escaping @Sendable (PeerIncoming) async -> Bool,
        deliver: @escaping @Sendable (PeerReceived) -> Void
    ) throws {
        self.identity = identity
        var info = info
        info.fingerprint = identity.fingerprint
        self.info = info
        self.directory = directory
        self.approve = approve
        self.deliver = deliver
        advertiser = try PeerAdvertiser(name: info.alias, identity: identity.identity, fingerprint: identity.fingerprint,
                                        trust: trust, deviceType: info.deviceType)
    }

    public func start() {
        advertiser.start(queue: queue) { [weak self] connection in
            guard let self else {
                connection.cancel()
                return
            }
            let wire = PeerWire(connection: connection, queue: self.queue)
            Task {
                // A request that fails only closes its own connection; the sender sees it fail.
                try? await self.serve(wire)
                wire.close()
            }
        }
    }

    public func stop() {
        advertiser.stop()
        lock.withLock { session = nil }
    }

    private func serve(_ wire: PeerWire) async throws {
        let head = try await wire.readHead()
        guard let target = URLComponents(string: head.start[1]) else { throw PeerWireError.malformed }
        var query: [String: String] = [:]
        for item in target.queryItems ?? [] { query[item.name] = item.value ?? "" }
        let presented = Self.peerFingerprint(wire.connection)
        switch (head.start[0], target.path) {
        case ("GET", "\(peerAPI)/info"):
            try await respond(wire, 200, JSONEncoder().encode(info))
        case ("POST", "\(peerAPI)/register"):
            _ = try await wire.body(head.headers, limit: 64 * 1024)
            try await respond(wire, 200, JSONEncoder().encode(info))
        case ("POST", "\(peerAPI)/prepare-upload"):
            let body = try await wire.body(head.headers, limit: 16 * 1024 * 1024)
            try await prepare(wire, body, presented: presented)
        case ("POST", "\(peerAPI)/upload"):
            try await upload(wire, head.headers, query, presented: presented)
        case ("POST", "\(peerAPI)/cancel"):
            lock.withLock {
                if session?.id == query["sessionId"], session?.fingerprint == presented { session = nil }
            }
            try await respond(wire, 200)
        default:
            try await respond(wire, 404)
        }
    }

    private static func peerFingerprint(_ connection: NWConnection) -> String? {
        guard let tls = connection.metadata(definition: NWProtocolTLS.definition) as? NWProtocolTLS.Metadata else { return nil }
        var leaf: String?
        _ = sec_protocol_metadata_access_peer_certificate_chain(tls.securityProtocolMetadata) { certificate in
            if leaf == nil {
                leaf = PeerTransport.fingerprint(of: sec_certificate_copy_ref(certificate).takeRetainedValue())
            }
        }
        return leaf
    }

    private func respond(_ wire: PeerWire, _ status: Int, _ body: Data = Data()) async throws {
        let head = "HTTP/1.1 \(status) \(status < 300 ? "OK" : "Refused")\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: \(body.count)\r\n\r\n"
        try await wire.send(Data(head.utf8) + body)
    }

    private func prepare(_ wire: PeerWire, _ body: Data, presented: String?) async throws {
        guard let request = try? JSONDecoder().decode(PeerPrepareRequest.self, from: body),
              !request.files.isEmpty, request.files.count <= 20_000 else {
            return try await respond(wire, 400)
        }
        guard let presented, presented == request.info.fingerprint.lowercased() else {
            return try await respond(wire, 403)
        }
        let free = lock.withLock { () -> Bool in
            if let session, Date().timeIntervalSince(session.activity) > 60 { self.session = nil }
            guard session == nil, !asking else { return false }
            asking = true
            return true
        }
        guard free else { return try await respond(wire, 409) }
        defer { lock.withLock { asking = false } }
        let files = Array(request.files.values)
        let message = files.count == 1 && files[0].fileType == "text/plain" && files[0].preview?.isEmpty == false ? files[0].preview : nil
        let clipboard = request.pulse?.clipboard ?? false
        guard await approve(PeerIncoming(from: request.info, files: files, clipboard: clipboard, message: message)) else {
            return try await respond(wire, 403)
        }
        if let message {
            deliver(.message(message, clipboard: clipboard))
            return try await respond(wire, 204)
        }
        var tokens: [String: String] = [:]
        var waiting: [String: (token: String, meta: PeerFileMeta)] = [:]
        for (key, meta) in request.files {
            let token = UUID().uuidString
            tokens[key] = token
            waiting[key] = (token, meta)
        }
        let id = UUID().uuidString
        let opened = Session(id: id, fingerprint: presented, waiting: waiting, activity: Date())
        lock.withLock { session = opened }
        try await respond(wire, 200, JSONEncoder().encode(PeerPrepareResponse(sessionId: id, files: tokens)))
    }

    private func upload(_ wire: PeerWire, _ headers: [String: String], _ query: [String: String], presented: String?) async throws {
        let claimed = lock.withLock { () -> PeerFileMeta? in
            guard let session, session.id == query["sessionId"], session.fingerprint == presented,
                  let file = session.waiting[query["fileId"] ?? ""], file.token == query["token"] else { return nil }
            self.session?.activity = Date()
            return file.meta
        }
        guard let meta = claimed, meta.size >= 0, meta.size < Int64.max - 1024 * 1024 else { return try await respond(wire, 403) }
        let destination = try reserve(meta.fileName)
        let part = destination.deletingLastPathComponent().appendingPathComponent(".\(UUID().uuidString).part")
        do {
            try Data().write(to: part, options: .withoutOverwriting)
            let handle = try FileHandle(forWritingTo: part)
            defer { try? handle.close() }
            var received: Int64 = 0
            try await wire.readBody(headers, limit: Int(meta.size) + 1024 * 1024) { chunk in
                try handle.write(contentsOf: chunk)
                received += Int64(chunk.count)
                lock.withLock { self.session?.activity = Date() }
            }
            guard received == meta.size else { throw PeerWireError.malformed }
            _ = try FileManager.default.replaceItemAt(destination, withItemAt: part)
        } catch {
            try? FileManager.default.removeItem(at: part)
            try? FileManager.default.removeItem(at: destination)
            try await respond(wire, 500)
            throw error
        }
        lock.withLock {
            session?.waiting[query["fileId"] ?? ""] = nil
            if session?.waiting.isEmpty == true { session = nil }
        }
        deliver(.file(destination))
        try await respond(wire, 200)
    }

    /// Creates an empty file for the sender's name below the save folder, never over an existing one.
    private func reserve(_ raw: String) throws -> URL {
        let trim = CharacterSet.whitespaces.union(CharacterSet(charactersIn: "."))
        var parts = raw.split(whereSeparator: { $0 == "/" || $0 == "\\" }).compactMap { part -> String? in
            let safe = String(part.map { $0 == ":" || $0.isNewline || $0 == "\0" ? "_" : $0 }).trimmingCharacters(in: trim)
            return safe.isEmpty ? nil : String(safe.prefix(60))
        }.suffix(8).map { $0 }
        let name = (parts.popLast() ?? "file") as NSString
        let folder = parts.reduce(directory) { $0.appendingPathComponent($1, isDirectory: true) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let suffix = name.pathExtension.isEmpty ? "" : ".\(name.pathExtension)"
        for number in 0..<10_000 {
            let candidate = number == 0 ? name as String : "\(name.deletingPathExtension) (\(number))\(suffix)"
            let url = folder.appendingPathComponent(candidate)
            if FileManager.default.fileExists(atPath: url.path) { continue }
            try Data().write(to: url, options: .withoutOverwriting)
            return url
        }
        throw CocoaError(.fileWriteFileExists)
    }
}
#endif
