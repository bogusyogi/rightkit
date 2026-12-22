#if os(iOS)
import SwiftUI

/// The last value SwiftUI reported, readable from any thread.
public final class SystemResourceUsageState: @unchecked Sendable {
    public static let shared = SystemResourceUsageState()

    private let lock = NSLock()
    private var value = false

    public var prefersReducedResourceUsage: Bool {
        lock.lock()
        defer { lock.unlock() }
        return value
    }

    public func update(_ value: Bool) {
        lock.lock()
        self.value = value
        lock.unlock()
    }
}

/// Hands the system's reduced-resource preference to `content` (false before iOS 27).
public struct SystemResourceUsageReader<Content: View>: View {
    private let content: (Bool) -> Content

    public init(@ViewBuilder content: @escaping (Bool) -> Content) {
        self.content = content
    }

    @ViewBuilder
    public var body: some View {
        if #available(iOS 27.0, *) {
            SystemResourceUsageReader27(content: content)
        } else {
            let _ = SystemResourceUsageState.shared.update(false)
            content(false)
                .onAppear {
                    SystemResourceUsageState.shared.update(false)
                }
        }
    }
}

@available(iOS 27.0, *)
private struct SystemResourceUsageReader27<Content: View>: View {
    @Environment(\.systemPrefersReducedResourceUsage) private var reducedResourceUsage
    let content: (Bool) -> Content

    var body: some View {
        let _ = SystemResourceUsageState.shared.update(reducedResourceUsage)
        content(reducedResourceUsage)
            .onAppear {
                SystemResourceUsageState.shared.update(reducedResourceUsage)
            }
            .onChange(of: reducedResourceUsage) { _, value in
                SystemResourceUsageState.shared.update(value)
            }
    }
}
#endif
