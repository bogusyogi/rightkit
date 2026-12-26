#if !os(watchOS)
import Foundation

public enum DaemonError: Error, Sendable, Equatable {
    case notConfigured
    case http(status: Int, body: String)
    case transport(String)
    case decoding(String)
    case cancelled
}
#endif
