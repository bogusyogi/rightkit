import Foundation

extension RecordingControlState {
    /// The value a system shortcut asking for the state gets: nil while idle.
    public var queryValue: String? {
        switch self {
        case .recording: return "recording"
        case .busy: return "busy"
        case .idle: return nil
        }
    }
}
