#if !os(watchOS)
import RightKitAgentClient
import RightKitTranscriptContent

/// A session transcript in the shape the export menu reads.
public struct SessionTranscriptSnapshot: RightKitTranscriptExportInput {
    public let transcriptExportSessionID: String
    public let transcriptExportTitle: String
    public let transcriptExportMessages: [RightKitTranscriptExportMessage]

    public init(sessionID: String, title: String, messages: [TranscriptMessage]) {
        transcriptExportSessionID = sessionID
        transcriptExportTitle = title
        transcriptExportMessages = messages.map { message in
            RightKitTranscriptExportMessage(
                id: message.id,
                role: message.role == .user ? .user : .bot,
                kind: message.role == .tool ? .activity : (message.role == .approval ? .options : .text),
                text: message.text,
                card: message.role == .approval
                    ? RightKitTranscriptExportCard(title: message.text)
                    : nil,
                tool: message.role == .tool
                    ? RightKitTranscriptExportTool(name: message.toolActivity?.name ?? message.text)
                    : nil
            )
        }
    }
}
#endif
