// On-demand resource packs (NSBundleResourceRequest). The host supplies the catalog and each pack's manifest schema.
#if os(iOS)
import Foundation
import Observation

public struct OnDemandResourcePack: Sendable, Equatable, Identifiable {
    public var id: String { tag }
    public let tag: String
    public let displayName: String
    public let approximateSizeBytes: Int64
    public let manifestFileName: String
    public let payloadFileNames: [String]
    public let manifestSchema: String

    public init(
        tag: String,
        displayName: String,
        approximateSizeBytes: Int64,
        manifestFileName: String = "manifest.json",
        payloadFileNames: [String] = [],
        manifestSchema: String = "odr-pack.v1"
    ) {
        self.tag = tag
        self.displayName = displayName
        self.approximateSizeBytes = approximateSizeBytes
        self.manifestFileName = manifestFileName
        self.payloadFileNames = payloadFileNames
        self.manifestSchema = manifestSchema
    }
}

public struct OnDemandResourceManifest: Codable, Sendable, Equatable {
    public let schema: String
    public let tag: String
    public let capabilities: [String]
    public let files: [String]

    fileprivate func validates(pack: OnDemandResourcePack) -> Bool {
        schema == pack.manifestSchema
            && tag == pack.tag
            && Set(files) == Set(pack.payloadFileNames)
            && !capabilities.contains(where: { $0.isEmpty })
    }
}

public enum OnDemandResourceState: Sendable, Equatable {
    case notFetched
    case fetching(progress: Double)
    case fetched
    case pinned
    case failed(OnDemandResourceError)

    /// What the person can do with a pack in this state.
    public var actions: [OnDemandResourceAction] {
        switch self {
        case .notFetched, .failed: return [.download]
        case .fetching: return [.cancel]
        case .fetched: return [.pin, .release]
        case .pinned: return [.unpin, .release]
        }
    }

    /// Whole percent downloaded of a progress fraction.
    public static func percent(_ progress: Double) -> Int { Int(progress * 100) }
}

public enum OnDemandResourceAction: Equatable, Sendable {
    case download, cancel, pin, unpin, release
}

public enum OnDemandResourceError: Sendable, Equatable, LocalizedError {
    case unknownTag(String)
    case noNetwork
    case insufficientSpace
    case cancelled
    case invalidManifest(String)
    case underlying(String)

    public var errorDescription: String? {
        switch self {
        case .unknownTag(let tag):
            return "\"\(tag)\" is not a declared resource pack."
        case .noNetwork:
            return "No network connection available to fetch this pack."
        case .insufficientSpace:
            return "Not enough free space to fetch this pack."
        case .cancelled:
            return "The fetch was cancelled."
        case .invalidManifest(let tag):
            return "\"\(tag)\" did not provide its declared portable-resource manifest."
        case .underlying(let message):
            return message
        }
    }

    static func from(_ error: Error) -> OnDemandResourceError {
        let nsError = error as NSError
        if nsError.domain == NSCocoaErrorDomain {
            switch nsError.code {
            case NSBundleOnDemandResourceOutOfSpaceError:
                return .insufficientSpace
            case NSBundleOnDemandResourceExceededMaximumSizeError:
                return .insufficientSpace
            case NSBundleOnDemandResourceInvalidTagError:
                return .unknownTag("")
            default:
                break
            }
        }
        if nsError.domain == NSURLErrorDomain, nsError.code == NSURLErrorNotConnectedToInternet {
            return .noNetwork
        }
        if nsError.domain == NSURLErrorDomain, nsError.code == NSURLErrorCancelled {
            return .cancelled
        }
        return .underlying(nsError.localizedDescription)
    }
}

public protocol OnDemandResourceRequesting: AnyObject {
    var loadingPriority: Double { get set }
    var progress: Progress { get }
    func beginAccessingResources(completionHandler: @escaping @Sendable (Error?) -> Void)
    func conditionallyBeginAccessingResources(completionHandler: @escaping @Sendable (Bool) -> Void)
    func endAccessingResources()
}

extension NSBundleResourceRequest: OnDemandResourceRequesting {}

public typealias OnDemandResourceRequestFactory =
    @Sendable (Set<String>) -> OnDemandResourceRequesting

public typealias OnDemandResourceManifestResolver =
    @Sendable (OnDemandResourcePack) -> OnDemandResourceManifest?

@MainActor
@Observable
public final class OnDemandResourceManager {
    public private(set) var catalog: [OnDemandResourcePack]
    public private(set) var fetchedPacks: [String] = []
    public private(set) var fetchedManifests: [String: OnDemandResourceManifest] = [:]
    public private(set) var states: [String: OnDemandResourceState] = [:]

    private let requestFactory: OnDemandResourceRequestFactory
    private let manifestResolver: OnDemandResourceManifestResolver
    private var activeRequests: [String: OnDemandResourceRequesting] = [:]
    private static let defaultLoadingPriority: Double = 0.5

    private var pinnedTags: Set<String> = []
    private var progressObservations: [String: NSKeyValueObservation] = [:]
    private var fetchGenerations: [String: UUID] = [:]

    public init(
        catalog: [OnDemandResourcePack],
        requestFactory: @escaping OnDemandResourceRequestFactory = { tags in
            NSBundleResourceRequest(tags: tags)
        },
        manifestResolver: @escaping OnDemandResourceManifestResolver = {
            OnDemandResourceManager.loadManifest(for: $0)
        }
    ) {
        self.catalog = catalog
        self.requestFactory = requestFactory
        self.manifestResolver = manifestResolver
        for pack in catalog {
            states[pack.tag] = .notFetched
        }
    }

    public func state(for tag: String) -> OnDemandResourceState {
        states[tag] ?? .notFetched
    }

    public var fetchedResourcePackTags: [String] { fetchedPacks }

    public var fetchedCapabilityIDs: [String] {
        fetchedManifests.values
            .flatMap(\.capabilities)
            .sorted()
    }

    public func refreshFetchedPacks() async {
        guard !catalog.isEmpty else { return }
        var resident: [String] = []
        for pack in catalog {
            if activeRequests[pack.tag] != nil,
                fetchedManifests[pack.tag] != nil {
                resident.append(pack.tag)
                continue
            }
            let request = requestFactory(Set([pack.tag]))
            let isResident = await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
                request.conditionallyBeginAccessingResources { available in
                    continuation.resume(returning: available)
                }
            }
            if isResident, let manifest = validatedManifest(for: pack) {
                resident.append(pack.tag)
                activeRequests[pack.tag] = request
                fetchedManifests[pack.tag] = manifest
                states[pack.tag] = pinnedTags.contains(pack.tag) ? .pinned : .fetched
            } else {
                request.endAccessingResources()
                fetchedManifests[pack.tag] = nil
                if isResident {
                    states[pack.tag] = .failed(.invalidManifest(pack.tag))
                } else {
                    states[pack.tag] = .notFetched
                }
            }
        }
        fetchedPacks = resident.sorted()
    }

    public func fetch(tag: String) async throws {
        guard let pack = catalog.first(where: { $0.tag == tag }) else {
            let error = OnDemandResourceError.unknownTag(tag)
            states[tag] = .failed(error)
            throw error
        }
        if case .fetched = states[pack.tag] { return }
        if case .pinned = states[pack.tag] { return }

        let request = requestFactory(Set([pack.tag]))
        let generation = UUID()
        activeRequests[pack.tag] = request
        fetchGenerations[pack.tag] = generation
        states[pack.tag] = .fetching(progress: 0)

        progressObservations[pack.tag] = observeProgress(of: request, tag: pack.tag)

        do {
            try await Self.beginAccessing(request)
            guard fetchGenerations[pack.tag] == generation else {
                throw OnDemandResourceError.cancelled
            }
            guard let manifest = validatedManifest(for: pack) else {
                throw OnDemandResourceError.invalidManifest(pack.tag)
            }
            commitFetch(of: pack, manifest: manifest)
        } catch {
            throw rollbackFetch(tag: pack.tag, generation: generation, error: error)
        }
    }

    private func observeProgress(of request: any OnDemandResourceRequesting, tag: String) -> NSKeyValueObservation {
        request.progress.observe(\.fractionCompleted, options: [.new]) { [weak self] progress, _ in
            let fraction = progress.fractionCompleted
            Task { @MainActor [weak self] in
                guard let self, case .fetching = self.states[tag] else { return }
                self.states[tag] = .fetching(progress: fraction)
            }
        }
    }

    private static func beginAccessing(_ request: any OnDemandResourceRequesting) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            request.beginAccessingResources { error in
                if let error {
                    continuation.resume(throwing: error)
                } else {
                    continuation.resume(returning: ())
                }
            }
        }
    }

    private func commitFetch(of pack: OnDemandResourcePack, manifest: OnDemandResourceManifest) {
        progressObservations[pack.tag] = nil
        fetchGenerations[pack.tag] = nil
        fetchedManifests[pack.tag] = manifest
        states[pack.tag] = pinnedTags.contains(pack.tag) ? .pinned : .fetched
        if !fetchedPacks.contains(pack.tag) {
            fetchedPacks = (fetchedPacks + [pack.tag]).sorted()
        }
    }

    private func rollbackFetch(tag: String, generation: UUID, error: Error) -> OnDemandResourceError {
        progressObservations[tag] = nil
        if fetchGenerations[tag] == generation {
            fetchGenerations[tag] = nil
            activeRequests[tag]?.endAccessingResources()
            activeRequests[tag] = nil
        }
        let typed = (error as? OnDemandResourceError) ?? OnDemandResourceError.from(error)
        if typed != .cancelled {
            states[tag] = .failed(typed)
        }
        return typed
    }

    public func cancelFetch(tag: String) {
        guard case .fetching = states[tag] else { return }
        activeRequests[tag]?.progress.cancel()
        progressObservations[tag] = nil
        fetchGenerations[tag] = nil
        activeRequests[tag]?.endAccessingResources()
        activeRequests[tag] = nil
        fetchedManifests[tag] = nil
        states[tag] = .notFetched
    }

    public func pin(tag: String) {
        pinnedTags.insert(tag)
        guard let request = activeRequests[tag] else { return }
        request.loadingPriority = NSBundleResourceRequestLoadingPriorityUrgent
        if case .fetched = states[tag] {
            states[tag] = .pinned
        }
    }

    public func unpin(tag: String) {
        pinnedTags.remove(tag)
        guard let request = activeRequests[tag] else { return }
        request.loadingPriority = Self.defaultLoadingPriority
        if case .pinned = states[tag] {
            states[tag] = .fetched
        }
    }

    public func release(tag: String) {
        pinnedTags.remove(tag)
        activeRequests[tag]?.endAccessingResources()
        activeRequests[tag] = nil
        progressObservations[tag] = nil
        fetchedManifests[tag] = nil
        states[tag] = .notFetched
        fetchedPacks.removeAll { $0 == tag }
    }

    private func validatedManifest(for pack: OnDemandResourcePack) -> OnDemandResourceManifest? {
        guard let manifest = manifestResolver(pack), manifest.validates(pack: pack) else {
            return nil
        }
        return manifest
    }

    @usableFromInline
    nonisolated static func loadManifest(for pack: OnDemandResourcePack) -> OnDemandResourceManifest? {
        let fileName = pack.manifestFileName as NSString
        let resource = fileName.deletingPathExtension
        let ext = fileName.pathExtension
        guard let url = Bundle.main.url(forResource: resource, withExtension: ext),
            let data = try? Data(contentsOf: url)
        else { return nil }
        return try? JSONDecoder().decode(OnDemandResourceManifest.self, from: data)
    }
}

extension OnDemandResourceManager {
    /// A failed download shows as the pack's state, so it is not thrown here.
    public func perform(_ action: OnDemandResourceAction, tag: String) {
        switch action {
        case .download: Task { try? await fetch(tag: tag) }
        case .cancel: cancelFetch(tag: tag)
        case .pin: pin(tag: tag)
        case .unpin: unpin(tag: tag)
        case .release: release(tag: tag)
        }
    }
}
#endif
