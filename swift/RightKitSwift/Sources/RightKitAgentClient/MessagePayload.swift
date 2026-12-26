#if !os(watchOS)
import Foundation

struct SessionMessageBody: Encodable, Equatable {
    let text: String
    let nonce: String
    let workspaceRoot: String?

    static func build(text: String, nonce: String, workspaceRoot: String?) -> SessionMessageBody {
        let trimmed = workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines)
        return SessionMessageBody(text: text, nonce: nonce, workspaceRoot: (trimmed?.isEmpty ?? true) ? nil : trimmed)
    }
}
#endif
