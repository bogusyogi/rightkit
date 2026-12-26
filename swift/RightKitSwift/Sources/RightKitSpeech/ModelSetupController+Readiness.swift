#if !os(watchOS)
import Foundation

public extension ModelSetupController {
    /// The selected model's directory, only once the model is installed and ready.
    var readyModelDirectory: URL? {
        phase == .ready ? modelDirectory : nil
    }

    /// Progress while the model is being downloaded or validated; nil in every other phase.
    var activeDownloadProgress: Double? {
        (phase == .downloading || phase == .validating) ? progress : nil
    }
}
#endif
