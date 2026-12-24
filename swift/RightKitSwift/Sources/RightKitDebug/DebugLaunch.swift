import Foundation
import RightKitStore

/// Launch switches of developer harnesses and previews.
public enum DebugLaunch {
    /// True only in a debug build launched with exactly `flag`; a release build reads nothing.
    public static func isSet(_ flag: String) -> Bool {
        #if DEBUG
        ProcessInfo.processInfo.arguments.contains(flag)
        #else
        false
        #endif
    }
}

#if DEBUG
public extension DebugLaunch {
    /// The step a test launch forces: the number after `flag`, else the environment variable, and 0 when
    /// either is present without a number. Nil in an ordinary launch.
    static func forcedStep(
        flag: String,
        environmentKey: String,
        arguments: LaunchArguments = LaunchArguments(),
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) -> Int? {
        let value = environment[environmentKey]
        guard arguments.contains(flag) || value != nil else { return nil }
        return arguments.intValue(for: flag) ?? value.flatMap(Int.init) ?? 0
    }
}
#endif
