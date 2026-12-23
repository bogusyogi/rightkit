import Foundation

/// The outcome of registering a font file: the name `Font.custom` takes, or the reason there is none.
public struct HubFontRegistration: Sendable, Equatable {
    public let name: String?
    public let problem: String?

    public init(name: String?, problem: String?) {
        self.name = name
        self.problem = problem
    }

    public var registered: Bool { name != nil }
}

/// The font name this process registered, kept once and shared by every page that draws in it.
public final class HubFontRegistry: @unchecked Sendable {
    public static let shared = HubFontRegistry()

    private let lock = NSLock()
    private var name: String?

    public init() {}

    /// The name a registration gave, or nil before one succeeded.
    public var registeredName: String? { lock.withLock { name } }

    /// Registers a font once. When a name is already kept, it is returned and `loadData` is not called.
    ///
    /// - Parameters:
    ///   - loadData: Reads the font file's bytes; nil when the host cannot find the file.
    ///   - missingProblem: The host's wording for a font file that `loadData` could not find.
    ///   - services: The platform that makes the bytes usable by name.
    public func register(
        loadData: () -> Data?,
        missingProblem: String,
        services: any HubPlatformServices
    ) -> HubFontRegistration {
        if let name = registeredName {
            return HubFontRegistration(name: name, problem: nil)
        }
        guard let data = loadData() else {
            return HubFontRegistration(name: nil, problem: missingProblem)
        }
        do {
            let name = try services.registerFont(data)
            lock.withLock { self.name = name }
            return HubFontRegistration(name: name, problem: nil)
        } catch {
            return HubFontRegistration(name: nil, problem: "\(error)")
        }
    }
}
