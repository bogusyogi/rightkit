#if !os(watchOS)
import Foundation

/// What running a chat on one execution target shares, costs and keeps, as the engine reports it.
public struct ExecutionTargetDisclosure: Decodable, Sendable, Equatable {
    public let target: String
    public let capabilities: [String]
    public let payer: String
    public let dataLocation: String
    public let shellTools: [String]
    public let background: String
    public let spend: String
    public let retention: String
    public let deletion: String
    public let credentials: String

    enum CodingKeys: String, CodingKey {
        case target, capabilities, payer, background, spend, retention, deletion, credentials
        case dataLocation = "data_location"
        case shellTools = "shell_tools"
    }
}

public struct LocalExecutionTargetInfo: Decodable, Sendable, Equatable, Identifiable {
    public let target: String
    public let label: String
    public let disclosure: ExecutionTargetDisclosure

    public var id: String { target }

    /// Reads the engine's target list and frees its string; a missing or unreadable list is empty.
    public static func load(
        read: () -> UnsafeMutablePointer<CChar>?,
        free: (UnsafeMutablePointer<CChar>) -> Void
    ) -> [LocalExecutionTargetInfo] {
        guard let pointer = read() else { return [] }
        defer { free(pointer) }
        let data = Data(String(cString: pointer).utf8)
        return (try? JSONDecoder().decode([LocalExecutionTargetInfo].self, from: data)) ?? []
    }
}
#endif
