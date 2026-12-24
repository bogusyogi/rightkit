#if !os(watchOS)
import Combine
import Foundation
import RightKitSpeech

/// The shared-model convention: apps that install the locked ASR model make it
/// visible in one App Group container so sibling apps skip the download. The
/// group, folder and file list come from the host and must match its siblings.
struct SharedModelConvention {
    let configuration: IngestConfiguration

    func sharedASRRoot() -> URL? {
        FileManager.default
            .containerURL(forSecurityApplicationGroupIdentifier: configuration.sharedModelGroupID)?
            .appendingPathComponent(configuration.sharedModelSubpath, isDirectory: true)
    }

    /// A partial copy never counts as installed. The runtime additionally
    /// demands the validator's ready marker before it will load — presence
    /// alone is not readiness.
    func isModelPresent(at directory: URL) -> Bool {
        configuration.requiredModelEntries.allSatisfy {
            FileManager.default.fileExists(atPath: directory.appendingPathComponent($0).path)
        }
    }
}

/// Locates the installed ASR model: the shared container first (free if a sibling app already
/// downloaded it), then this app's own folder. RightKitSpeech's `ModelSetupController` downloads and
/// installs it; call `refresh()` when its phase changes.
@MainActor
public final class ModelInstallStore: ObservableObject {
    public enum Source: Equatable, Sendable { case shared, local }

    @Published public private(set) var installedSource: Source?

    private let sharedRoot: URL?
    private let localRoot: URL
    private let configuration: IngestConfiguration

    private var convention: SharedModelConvention { SharedModelConvention(configuration: configuration) }

    public init(configuration: IngestConfiguration) {
        self.configuration = configuration
        self.sharedRoot = SharedModelConvention(configuration: configuration).sharedASRRoot()
        self.localRoot = configuration.localModelRoot
        refresh()
    }

    public var isInstalled: Bool { installedSource != nil }

    public var installedModelURL: URL? {
        switch installedSource {
        case .shared: return sharedRoot?.appendingPathComponent(configuration.modelDirectoryName, isDirectory: true)
        case .local: return localRoot.appendingPathComponent(configuration.modelDirectoryName, isDirectory: true)
        case nil: return nil
        }
    }

    /// Shared container wins: if a sibling already downloaded and validated
    /// the model, this app reuses that copy and downloads nothing.
    public func refresh() {
        if let sharedRoot, isReady(at: sharedRoot) {
            installedSource = .shared
        } else if isReady(at: localRoot) {
            installedSource = .local
        } else {
            installedSource = nil
        }
    }

    private func isReady(at root: URL) -> Bool {
        let directory = root.appendingPathComponent(configuration.modelDirectoryName, isDirectory: true)
        return convention.isModelPresent(at: directory)
            && ParakeetEngine.isReady(modelDirectory: directory)
    }
}
#endif
