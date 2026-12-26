#if !os(watchOS)
// Git operations over a host-supplied engine that takes a JSON request and returns a JSON envelope.
import Foundation

/// The host's C entry points: `execute` runs one JSON request, `release` frees the string it returned.
public struct LocalGitEngine: Sendable {
    public let execute: @Sendable (UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?
    public let release: @Sendable (UnsafeMutablePointer<CChar>) -> Void

    public init(
        execute: @escaping @Sendable (UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>?,
        release: @escaping @Sendable (UnsafeMutablePointer<CChar>) -> Void
    ) {
        self.execute = execute
        self.release = release
    }
}
#endif
