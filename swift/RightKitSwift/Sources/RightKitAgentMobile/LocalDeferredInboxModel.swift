#if !os(watchOS)
import Foundation
import Observation

/// The identifiers and text the host's on-device inbox actions send.
public struct LocalDeferredInboxValues: Sendable {
    public var workIDPrefix: String
    public var resolutionContent: String
    public var messageChannel: String
    public var messageBody: String

    public init(workIDPrefix: String, resolutionContent: String, messageChannel: String, messageBody: String) {
        self.workIDPrefix = workIDPrefix
        self.resolutionContent = resolutionContent
        self.messageChannel = messageChannel
        self.messageBody = messageBody
    }
}

/// Deferred work and the async inbox of one runtime. A failed call keeps what was shown.
@MainActor
@Observable
public final class LocalDeferredInboxModel {
    public private(set) var snapshot = LocalDeferredInboxSnapshot(messages: [], droppedTotal: 0, pendingCount: 0)
    public private(set) var pendingID: String?
    public var error: String?
    public private(set) var isWorking = false
    private let values: LocalDeferredInboxValues

    public init(values: LocalDeferredInboxValues) {
        self.values = values
    }

    public func deferWork(_ bridge: LocalDeferredInboxBridge) {
        let id = "\(values.workIDPrefix)\(UUID().uuidString.lowercased())"
        perform {
            try bridge.deferWork(id: id)
            pendingID = id
        }
    }

    public func resolveWork(_ bridge: LocalDeferredInboxBridge) {
        guard let pendingID else { return }
        perform {
            try bridge.resolveWork(id: pendingID, content: values.resolutionContent)
            self.pendingID = nil
            refresh(bridge)
        }
    }

    public func postLocalCompletion(_ bridge: LocalDeferredInboxBridge) {
        perform {
            try bridge.postLocalMessage(channel: values.messageChannel, body: values.messageBody)
            refresh(bridge)
        }
    }

    public func acknowledge(_ id: UInt64, on bridge: LocalDeferredInboxBridge) {
        perform {
            try bridge.acknowledge(through: id)
            refresh(bridge)
        }
    }

    public func refresh(_ bridge: LocalDeferredInboxBridge) {
        perform { snapshot = try bridge.read() }
    }

    private func perform(_ action: () throws -> Void) {
        isWorking = true
        defer { isWorking = false }
        do {
            try action()
        } catch {
            self.error = error.localizedDescription
        }
    }
}

extension LocalDeferredInboxModel {
    /// One piece of deferred work waits at a time.
    public var canDeferWork: Bool { !isWorking && pendingID == nil }
    public var canResolveWork: Bool { !isWorking && pendingID != nil }
}
#endif
