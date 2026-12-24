#if os(macOS)
import Foundation

public enum RightKitTerminationSignal {
    /// Runs `handler` on the main queue when `number` arrives, in place of the process ending at once, so an
    /// app can quit the way it does from its menu. Keep the returned source for as long as that should hold.
    public static func observe(_ number: Int32 = SIGTERM,
                               _ handler: @escaping @MainActor () -> Void) -> any DispatchSourceSignal {
        signal(number, SIG_IGN)
        let source = DispatchSource.makeSignalSource(signal: number, queue: .main)
        source.setEventHandler { MainActor.assumeIsolated { handler() } }
        source.resume()
        return source
    }
}
#endif
