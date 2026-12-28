import Foundation

private struct TerminalHello: Decodable {
    struct Terminal: Decodable { let allowed: Bool }
    let terminal: Terminal?
}

extension MeshChatClient {
    public func terminalOffered(peer: Peer) async -> Bool {
        let hello: TerminalHello? = try? await call(peer, "phone.hello", params: [:], timeout: 20)
        return hello?.terminal?.allowed == true
    }
}
