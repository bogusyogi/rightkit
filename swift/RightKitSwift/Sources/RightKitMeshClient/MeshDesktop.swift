import Foundation

private struct DesktopHello: Decodable { let methods: [String] }

extension MeshChatClient {
    public func desktopOffered(peer: Peer) async -> Bool {
        let hello: DesktopHello? = try? await call(peer, "phone.hello", params: [:], timeout: 20)
        return hello?.methods.contains("desktop.start") == true
    }
}
