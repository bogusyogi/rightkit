import Foundation

public enum FilePreviewError: Error, Equatable, LocalizedError, Sendable {
    case invalidRoot
    case pathOutsideRoot
    case fileNotFound
    case directoryExpected
    case fileExpected
    case binaryFile
    case fileTooLarge(limit: Int)
    case staleRevision(expected: String, actual: String)
    case invalidReference
    case io(String)

    public var errorDescription: String? {
        switch self {
        case .invalidRoot:
            return "Workspace root is unavailable."
        case .pathOutsideRoot:
            return "That path is outside the selected workspace."
        case .fileNotFound:
            return "File or directory was not found."
        case .directoryExpected:
            return "A directory is required for this operation."
        case .fileExpected:
            return "A regular file is required for this operation."
        case .binaryFile:
            return "Binary file preview is unavailable."
        case let .fileTooLarge(limit):
            return "File is larger than \(ByteCountFormatter.string(fromByteCount: Int64(limit), countStyle: .file))."
        case let .staleRevision(expected, actual):
            let expectedText = expected.isEmpty ? "none" : expected
            let actualText = actual.isEmpty ? "none" : actual
            return "File changed since it was opened (expected \(expectedText), found \(actualText)). Reload before saving."
        case .invalidReference:
            return "That file reference could not be resolved."
        case let .io(message):
            return message
        }
    }
}
