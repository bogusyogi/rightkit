import Foundation
import RightKitEngineClient

// `PasskeyEngineTransport` over RightKitSwift's `EngineClient` (for the engine: `AttachedEngine`, a verified Unix-socket
// client of a resident daemon service). This adapter only carries bytes and maps the error frame's code.

public struct EngineClientTransport: PasskeyEngineTransport {
    private let client: any EngineClient
    private let timeout: Duration

    public init(client: any EngineClient, timeout: Duration = .seconds(30)) {
        self.client = client
        self.timeout = timeout
    }

    public func call(method: String, params: Data) async throws -> Data {
        do {
            return try await client.call(method, params: params, timeout: timeout, onEvent: nil)
        } catch let error as EngineError {
            // `engine_unavailable` is RightKitEngineClient's "nothing to talk to". Every other code is the service's own.
            if error.code == "engine_unavailable" { throw EngineTransportFailure.unreachable }
            if error.code == "host_identity" { throw EngineTransportFailure.hostNotVerified }
            throw EngineTransportFailure.service(code: error.code)
        } catch is CancellationError {
            throw ProviderError.userCancelled
        } catch {
            throw EngineTransportFailure.unreachable
        }
    }
}

#if os(macOS)
public enum MacEngineConnection {
    /// A passkey service of the engine as an `AttachedEngine`. `stateDirectory` is where the engine writes its discovery
    /// record; `engineExecutable` is the binary the verified connect must find on the other end; `app` is the service's
    /// app label; `engineName` is the engine's name. The events method is required by the initializer and is unused here
    /// (this client never subscribes), so any stable string will do.
    public static func makeAttachedEngine(stateDirectory: URL, engineExecutable: URL,
                                          app: String, engineName: String) -> AttachedEngine {
        AttachedEngine(
            stateDirectory: stateDirectory,
            expectedExecutables: [engineExecutable],
            app: app,
            engineName: engineName,
            eventsPollMethod: "events.poll"
        )
    }
}
#endif
