#if !os(watchOS)
import Foundation
import Observation

@MainActor
@Observable
public final class LocalSessionRecap {
    public private(set) var text: String?
    public private(set) var briefing: LocalSessionBriefing?

    public init() {}

    public func reset() {
        text = nil
        briefing = nil
    }

    public func refresh(from runtime: LocalRuntime) async {
        do {
            briefing = try await runtime.sessionBriefing()
            text = briefing?.recap
        } catch {
            text = try? await runtime.sessionRecap()
        }
    }
}
#endif
