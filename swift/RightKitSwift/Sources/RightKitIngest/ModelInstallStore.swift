#if !os(watchOS)
import Combine
import Foundation
import RightKitArtifacts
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

/// Locates and installs the one locked ASR model. Resolution order:
/// 1. the shared container (free if a sibling app already
///    downloaded it), 2. this app's own container. New installs land in the
/// shared root when the entitlement grants it, so the sharing is symmetric.
@MainActor
public final class ModelInstallStore: ObservableObject {
    public enum Source: Equatable, Sendable { case shared, local }

    @Published public private(set) var installedSource: Source?
    @Published public private(set) var lastError: String?
    @Published public private(set) var isInstalling = false

    private let sharedRoot: URL?
    private let localRoot: URL
    private let configuration: IngestConfiguration

    private var convention: SharedModelConvention { SharedModelConvention(configuration: configuration) }

    public init(configuration: IngestConfiguration) {
        self.configuration = configuration
        self.sharedRoot = SharedModelConvention(configuration: configuration).sharedASRRoot()
        self.localRoot = configuration.localModelRoot
        try? FileManager.default.createDirectory(at: self.localRoot, withIntermediateDirectories: true)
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

    /// Files-app import. The archive was hand-picked by the user, so there
    /// is no pinned checksum; the installer still enforces the single
    /// top-level directory and safe archive members. Install alone isn't
    /// enough — every Core ML stage must load before the model is marked
    /// ready, so a bad archive fails here rather than mid-transcription.
    public func importArchive(at url: URL) async {
        lastError = nil
        isInstalling = true
        defer { isInstalling = false }

        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let destinationRoot = sharedRoot ?? localRoot
        do {
            try FileManager.default.createDirectory(at: destinationRoot, withIntermediateDirectories: true)
            let descriptor = ArtifactDescriptor(
                topLevelDirectory: configuration.modelDirectoryName,
                expectedSHA256: nil
            )
            // No pinned checksum exists for a hand-picked archive, so the
            // unverified install is an explicit opt-in. Validation runs on
            // the activated directory; a throw restores the previous model.
            try await ArtifactInstaller.install(
                archive: url,
                descriptor: descriptor,
                destinationRoot: destinationRoot,
                options: InstallOptions(
                    allowUnverified: true,
                    postActivationValidation: { installed in
                        _ = try await Task.detached(priority: .userInitiated) {
                            try ParakeetEngine.validate(modelDirectory: installed)
                        }.value
                    }
                )
            )
            LoadedParakeet.shared.invalidate()
            configuration.record("asr_model_installed", [:])
        } catch {
            lastError = configuration.text(.modelInstallFailed(error.localizedDescription))
            configuration.record("asr_model_install_failed", [:])
        }
        refresh()
    }
}
#endif
