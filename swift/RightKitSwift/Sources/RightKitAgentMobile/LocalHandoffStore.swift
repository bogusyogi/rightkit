#if !os(watchOS)
import Foundation
import Observation
import RightKitTranscriptContent

public enum LocalHandoffTarget: String, CaseIterable, Codable, Sendable {
    case local
    case cloud
    case computer
}

public enum LocalHandoffPhase: Equatable, Sendable {
    case idle
    case quiescingSource
    case sourceQuiesced
    case resumingDestination
    case completed
    case failed(String)
}

extension LocalHandoffPhase {
    /// True from the source being quiesced until the destination answers.
    public var isInFlight: Bool {
        switch self {
        case .quiescingSource, .sourceQuiesced, .resumingDestination:
            return true
        case .idle, .completed, .failed:
            return false
        }
    }
}

@MainActor
@Observable
public final class LocalHandoffStore {
    public private(set) var phase: LocalHandoffPhase = .idle
    public private(set) var source: LocalHandoffTarget?
    public private(set) var destination: LocalHandoffTarget?
    public private(set) var summary: String?

    public func setSummary(_ text: String?) {
        summary = text
    }

    public enum Problem: Sendable {
        case sameTarget
        case quiesce(LocalHandoffTarget, any Error)
        case export(any Error)
        case resume(LocalHandoffTarget, any Error)
    }

    public struct Bridge: Sendable {
        public var quiesceSource: @Sendable (_ sessionID: String, _ source: LocalHandoffTarget) async throws -> Void
        public var exportPackage: @Sendable (_ sessionID: String) async throws -> Data
        public var resumeAtDestination:
            @Sendable (
                _ sessionID: String,
                _ destination: LocalHandoffTarget,
                _ package: RightKitSessionPackage
            ) async throws -> Void

        public init(
            quiesceSource: @escaping @Sendable (String, LocalHandoffTarget) async throws -> Void,
            exportPackage: @escaping @Sendable (String) async throws -> Data,
            resumeAtDestination:
                @escaping @Sendable (String, LocalHandoffTarget, RightKitSessionPackage) async throws -> Void
        ) {
            self.quiesceSource = quiesceSource
            self.exportPackage = exportPackage
            self.resumeAtDestination = resumeAtDestination
        }
    }

    private let bridge: Bridge
    private let describe: @Sendable (Problem) -> String

    public init(bridge: Bridge, describe: @escaping @Sendable (Problem) -> String) {
        self.describe = describe
        self.bridge = bridge
    }

    public func beginHandoff(
        sessionID: String,
        from source: LocalHandoffTarget,
        to destination: LocalHandoffTarget
    ) async {
        guard source != destination else {
            phase = .failed(describe(.sameTarget))
            return
        }
        self.source = source
        self.destination = destination
        summary = nil
        phase = .quiescingSource

        do {
            try await bridge.quiesceSource(sessionID, source)
        } catch {
            phase = .failed(describe(.quiesce(source, error)))
            return
        }
        phase = .sourceQuiesced

        let packageData: Data
        do {
            packageData = try await bridge.exportPackage(sessionID)
        } catch {
            phase = .failed(describe(.export(error)))
            return
        }

        let package: RightKitSessionPackage
        do {
            package = try RightKitSessionPackageImporter.decode(packageData)
        } catch {
            phase = .failed(error.localizedDescription)
            return
        }

        phase = .resumingDestination
        do {
            try await bridge.resumeAtDestination(sessionID, destination, package)
        } catch {
            phase = .failed(describe(.resume(destination, error)))
            return
        }

        phase = .completed
    }

    public func reset() {
        phase = .idle
        source = nil
        destination = nil
        summary = nil
    }
}

extension LocalHandoffTarget {
    /// Everywhere a session can move from here.
    public var destinations: [LocalHandoffTarget] { Self.allCases.filter { $0 != self } }
}

extension LocalHandoffStore {
    public func canBegin(to destination: LocalHandoffTarget?) -> Bool {
        destination != nil && !phase.isInFlight
    }
}
#endif
