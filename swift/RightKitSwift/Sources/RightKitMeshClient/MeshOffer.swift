import Foundation

/// What a computer's `phone.hello` offers this phone.
public struct ComputerOffer: Sendable, Equatable {
    /// The computer can serve a remote desktop session.
    public let desktop: Bool
    /// The computer's owner switched the terminal on for this phone.
    public let terminal: Bool

    public init(desktop: Bool = false, terminal: Bool = false) {
        self.desktop = desktop
        self.terminal = terminal
    }

    /// An answer that cannot be read offers nothing.
    init(hello: Data) {
        let answer = try? JSONDecoder().decode(Hello.self, from: hello)
        self.init(answer)
    }

    fileprivate init(_ hello: Hello?) {
        self.init(desktop: hello?.methods?.contains("desktop.start") == true, terminal: hello?.terminal?.allowed == true)
    }
}

private struct Hello: Decodable {
    struct Terminal: Decodable { let allowed: Bool }
    let methods: [String]?
    let terminal: Terminal?
}

extension MeshChatClient {
    public func offered(peer: Peer) async -> ComputerOffer {
        let hello: Hello? = try? await call(peer, "phone.hello", params: [:], timeout: 20)
        return ComputerOffer(hello)
    }
}
