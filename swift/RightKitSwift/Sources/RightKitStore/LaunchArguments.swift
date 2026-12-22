import Foundation

/// Reads `--flag value` and `--flag=value` from a launch argument list.
public struct LaunchArguments: Sendable {
    public let arguments: [String]

    public init(_ arguments: [String] = ProcessInfo.processInfo.arguments) {
        self.arguments = arguments
    }

    /// The argument after `flag`, else the text after `flag=`.
    public func value(for flag: String) -> String? {
        separateValue(for: flag) ?? joinedValue(for: flag)
    }

    /// As ``value(for:)``, but a following argument that is not a number falls back to `flag=`.
    public func intValue(for flag: String) -> Int? {
        separateValue(for: flag).flatMap(Int.init) ?? joinedValue(for: flag).flatMap(Int.init)
    }

    /// The flag is present in either form.
    public func contains(_ flag: String) -> Bool {
        arguments.contains(flag) || arguments.contains { $0.hasPrefix("\(flag)=") }
    }

    private func separateValue(for flag: String) -> String? {
        guard let index = arguments.firstIndex(of: flag), index + 1 < arguments.count else { return nil }
        return arguments[index + 1]
    }

    private func joinedValue(for flag: String) -> String? {
        arguments.first { $0.hasPrefix("\(flag)=") }
            .map { String($0.dropFirst(flag.count + 1)) }
    }
}
