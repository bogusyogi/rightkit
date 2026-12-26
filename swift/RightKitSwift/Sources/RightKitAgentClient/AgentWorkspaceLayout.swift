#if !os(watchOS)
import Foundation

/// Where an agent host keeps its files inside a workspace. The host names the data directory.
public struct AgentWorkspaceLayout: Equatable, Sendable {
    public let dataDirectory: String

    public init(dataDirectory: String) {
        self.dataDirectory = dataDirectory
    }

    public var runtimeDirectory: String { "\(dataDirectory)/runtime" }
    public var attachmentsDirectory: String { "\(dataDirectory)/attachments" }
    public var skillsDirectory: String { "\(dataDirectory)/skills" }
    public var brokerJournal: String { "\(dataDirectory)/sentinel/broker.jsonl" }

    public func runtimeURL(in workspace: URL) -> URL { workspace.appendingPathComponent(runtimeDirectory) }
    public func skillsURL(in workspace: URL) -> URL { workspace.appendingPathComponent(skillsDirectory) }
}
#endif
