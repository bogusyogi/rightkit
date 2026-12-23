import Foundation

/// An agent's request to use the browser for some sites, waiting for the owner.
public struct BrowserRequest: Identifiable, Sendable, Hashable, Decodable {
    public let id: String
    public let sites: [String]
    public let reason: String
    public let chat: String
    public let device: String
    public let expiresMs: UInt64?

    private enum Keys: String, CodingKey { case id, sites, reason, chat, device, expiresMs = "expires_ms" }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        id = try c.decode(String.self, forKey: .id)
        sites = (try? c.decode([String].self, forKey: .sites)) ?? []
        reason = (try? c.decode(String.self, forKey: .reason)) ?? ""
        chat = (try? c.decode(String.self, forKey: .chat)) ?? ""
        device = (try? c.decode(String.self, forKey: .device)) ?? ""
        expiresMs = try? c.decode(UInt64.self, forKey: .expiresMs)
    }

    public var siteList: String { sites.joined(separator: ", ") }
}

/// A browser session on a computer.
public struct BrowserSession: Identifiable, Sendable, Hashable, Decodable {
    public var id: String { session }
    public let session: String
    public let sites: [String]
    public let chat: String
    public let state: String
    public let url: String
    public let title: String

    private enum Keys: String, CodingKey { case session, sites, chat, state, url, title }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        session = try c.decode(String.self, forKey: .session)
        sites = (try? c.decode([String].self, forKey: .sites)) ?? []
        chat = (try? c.decode(String.self, forKey: .chat)) ?? ""
        state = (try? c.decode(String.self, forKey: .state)) ?? ""
        url = (try? c.decode(String.self, forKey: .url)) ?? ""
        title = (try? c.decode(String.self, forKey: .title)) ?? ""
    }

    public var needsOwner: Bool { state == "needs-owner" }
}

public struct BrowserFrame: Sendable {
    public let seq: Int
    public let jpeg: Data
    public let width: Int
    public let height: Int
    public let url: String
    public let title: String

    public init(seq: Int, jpeg: Data, width: Int, height: Int, url: String, title: String) {
        self.seq = seq
        self.jpeg = jpeg
        self.width = width
        self.height = height
        self.url = url
        self.title = title
    }
}

public enum BrowserInputEvent: Sendable, Equatable {
    case click(x: Int, y: Int)
    case text(String)
    case key(String)
    case scroll(dy: Int)

    public var wire: [String: Any] {
        switch self {
        case .click(let x, let y): ["type": "click", "x": x, "y": y]
        case .text(let text): ["type": "text", "text": text]
        case .key(let key): ["type": "key", "key": key]
        case .scroll(let dy): ["type": "scroll", "dy": dy]
        }
    }
}

/// The browser calls to a paired computer.
public protocol BrowserMeshClient: Sendable {
    func browserPending(peer: Peer) async throws -> [BrowserRequest]
    func browserSessions(peer: Peer) async throws -> [BrowserSession]
    func browserChallenge(peer: Peer, id: String) async throws -> String
    func browserApprove(peer: Peer, id: String, nonce: String, keyID: String, sig: String) async throws -> String
    func browserDeny(peer: Peer, id: String) async throws
    func browserFrame(peer: Peer, session: String, afterSeq: Int) async throws -> BrowserFrame
    func browserInput(peer: Peer, session: String, events: [BrowserInputEvent]) async throws
    func browserDone(peer: Peer, session: String) async throws
}

private struct BrowserNonce: Decodable { let nonce: String }
private struct BrowserSessionID: Decodable { let session: String }
private struct BrowserNothing: Decodable {}

private struct BrowserFrameReply: Decodable {
    let seq: Int
    let jpegB64: String
    let width: Int
    let height: Int
    let url: String?
    let title: String?

    private enum Keys: String, CodingKey { case seq, jpegB64 = "jpeg_b64", width, height, url, title }
}

extension MeshChatClient: BrowserMeshClient {
    public func browserPending(peer: Peer) async throws -> [BrowserRequest] {
        try await call(peer, "browser.pending", params: [:], timeout: 20)
    }

    public func browserSessions(peer: Peer) async throws -> [BrowserSession] {
        try await call(peer, "browser.sessions", params: [:], timeout: 20)
    }

    public func browserChallenge(peer: Peer, id: String) async throws -> String {
        let got: BrowserNonce = try await call(peer, "browser.challenge", params: ["id": id], timeout: 20)
        return got.nonce
    }

    public func browserApprove(peer: Peer, id: String, nonce: String, keyID: String, sig: String) async throws -> String {
        let got: BrowserSessionID = try await call(
            peer, "browser.approve", params: ["id": id, "nonce": nonce, "key_id": keyID, "sig": sig], timeout: 30
        )
        return got.session
    }

    public func browserDeny(peer: Peer, id: String) async throws {
        let _: BrowserNothing = try await call(peer, "browser.deny", params: ["id": id], timeout: 20)
    }

    public func browserFrame(peer: Peer, session: String, afterSeq: Int) async throws -> BrowserFrame {
        let got: BrowserFrameReply = try await call(
            peer, "browser.frame", params: ["session": session, "after_seq": afterSeq], timeout: 10
        )
        guard let jpeg = Data(base64Encoded: got.jpegB64), got.width > 0, got.height > 0 else {
            throw ChatError(code: "bad_frame", message: configuration.wording.pictureUnreadable, retryable: true)
        }
        return BrowserFrame(seq: got.seq, jpeg: jpeg, width: got.width, height: got.height,
                            url: got.url ?? "", title: got.title ?? "")
    }

    public func browserInput(peer: Peer, session: String, events: [BrowserInputEvent]) async throws {
        let _: BrowserNothing = try await call(
            peer, "browser.input", params: ["session": session, "events": events.map(\.wire)], timeout: 20
        )
    }

    public func browserDone(peer: Peer, session: String) async throws {
        let _: BrowserNothing = try await call(peer, "browser.done", params: ["session": session], timeout: 20)
    }
}
