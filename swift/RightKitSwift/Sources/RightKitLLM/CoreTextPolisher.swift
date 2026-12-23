import Foundation

/// The kind of AI rewrite the engine's router picked. Raw values are the engine's wire numbers.
public enum AITransformMode: UInt8, Sendable {
    case polish = 1
    case prompt = 2
    case summarize = 3
}

/// Calls a host's native cleanup engine. The engine's symbols live in the host's static library, so
/// the host passes them in; every returned string is released with `free`.
public struct CoreTextPolisher {
    public typealias RouteFunction = (UnsafePointer<CChar>, UnsafeMutablePointer<UInt8>) -> UnsafeMutablePointer<CChar>?
    public typealias PolishFunction = (UnsafePointer<CChar>, Bool) -> UnsafeMutablePointer<CChar>?
    public typealias FreeFunction = (UnsafeMutablePointer<CChar>) -> Void

    private let route: RouteFunction
    private let polish: PolishFunction
    private let free: FreeFunction

    public init(route: @escaping RouteFunction, polish: @escaping PolishFunction, free: @escaping FreeFunction) {
        self.route = route
        self.polish = polish
        self.free = free
    }

    public func routeAITransform(_ text: String) -> (text: String, mode: AITransformMode) {
        var rawMode = AITransformMode.polish.rawValue
        let output: String? = text.withCString { input in
            guard let value = route(input, &rawMode) else { return nil }
            defer { free(value) }
            return String(cString: value)
        }
        return (output ?? text, AITransformMode(rawValue: rawMode) ?? .polish)
    }

    /// Engine cleanup followed by the user's rules; the Swift cleanup when the engine returns nothing.
    public func apply(_ text: String, aggressive: Bool, rules: UserTextRules = .empty) -> String {
        let output: String? = text.withCString { input in
            guard let value = polish(input, aggressive) else { return nil }
            defer { free(value) }
            return String(cString: value)
        }
        guard let output else {
            return TranscriptPolisher.apply(text, mode: aggressive ? .polish : .clean, rules: rules)
        }
        return UserTextRuleApplier.apply(output, rules: rules)
    }
}
