import Foundation

private struct SpotCurrentReply: Decodable {
    let active: Bool
    let id: String?
    let label: String?
    let app: String?
}

private struct SpotFrameReply: Decodable { let data: String }
private struct SpotNothing: Decodable {}

extension MeshChatClient {
    public func spotCurrent(peer: Peer) async throws -> SpotTakeover? {
        let got: SpotCurrentReply = try await call(peer, "spot.current", params: [:], timeout: 20)
        guard got.active, let id = got.id else { return nil }
        return SpotTakeover(id: id, label: got.label ?? "", app: got.app ?? "")
    }

    public func spotFrame(peer: Peer, id: String) async throws -> Data {
        let got: SpotFrameReply = try await call(peer, "spot.frame", params: ["id": id], timeout: 20)
        guard let picture = Data(base64Encoded: got.data) else {
            throw ChatError(code: "bad_frame", message: configuration.wording.pictureUnreadable, retryable: true)
        }
        return picture
    }

    public func spotInput(peer: Peer, id: String, events: [SpotEvent]) async throws {
        let _: SpotNothing = try await call(
            peer, "spot.input", params: ["id": id, "events": events.map(\.wire)], timeout: 20
        )
    }

    public func spotEnd(peer: Peer, id: String, done: Bool) async throws {
        let _: SpotNothing = try await call(
            peer, "spot.end", params: ["id": id, "outcome": done ? "done" : "cancelled"], timeout: 20
        )
    }
}
