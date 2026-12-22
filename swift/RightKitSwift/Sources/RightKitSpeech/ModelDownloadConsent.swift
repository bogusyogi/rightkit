#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
import Foundation
import Network

public enum MeteredNetwork {
    /// The current path is cellular or marked expensive.
    public static func isMetered() async -> Bool {
        let monitor = NWPathMonitor()
        defer { monitor.cancel() }
        for await path in monitor {
            return path.usesInterfaceType(.cellular) || path.isExpensive
        }
        return false
    }
}

public enum ModelDownloadConsent {
    /// On a metered path nothing is downloaded: `askConsent` runs and the user decides.
    /// Otherwise `proceed` runs with cellular downloads not allowed.
    @MainActor
    public static func request(
        isMetered: @Sendable () async -> Bool = { await MeteredNetwork.isMetered() },
        askConsent: @MainActor () -> Void,
        proceed: @MainActor (_ allowsCellular: Bool) -> Void
    ) async {
        if await isMetered() {
            askConsent()
        } else {
            proceed(false)
        }
    }
}

/// What "Continue" on the model choice page does for the model's current phase.
public enum ModelChoiceContinuation: Equatable, Sendable {
    /// The model is ready: skip the download page.
    case advance
    /// The files are present: show the download page and finish preparing them.
    case finish
    /// Nothing usable on disk: ask to download.
    case download
}

public extension ModelPhase {
    var choiceContinuation: ModelChoiceContinuation {
        if self == .ready { return .advance }
        return needsFinishing ? .finish : .download
    }
}

public extension ModelSetupController {
    /// Records the user's cellular choice, then prepares the selected model if idle.
    func startDownload(allowsCellular: Bool) {
        setAllowsCellularModelDownloads(allowsCellular)
        startPreparingModelIfIdle()
    }
}
#endif
