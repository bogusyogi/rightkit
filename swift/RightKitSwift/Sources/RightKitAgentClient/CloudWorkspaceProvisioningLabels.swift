#if !os(watchOS)
import Foundation

public struct CloudWorkspaceProvisioningLabels: Sendable {
    public var statusDisconnected: String
    public var statusPending: String
    public var statusConnected: String
    public var statusUnknown: String
    public var notConnected: String
    public var reconnectRequired: String
    public var workspaceNotReady: String
    public var workspaceLimit: String
    public var connectPending: String
    public var unreachable: String
    public var unreadableReply: String
    public var notConfigured: String
    public var unknownError: String
    public var statusConnectedAs: @Sendable (String) -> String
    public var httpError: @Sendable (Int) -> String

    public init(
        statusDisconnected: String = "Not connected",
        statusPending: String = "Connection pending",
        statusConnected: String = "Connected",
        statusUnknown: String = "State unknown",
        notConnected: String = "The account is not connected",
        reconnectRequired: String = "The account needs to be reconnected",
        workspaceNotReady: String = "The workspace is not ready yet",
        workspaceLimit: String = "Workspace limit reached",
        connectPending: String = "A sign-in is already waiting",
        unreachable: String = "Could not reach the host",
        unreadableReply: String = "The reply could not be read",
        notConfigured: String = "No host is configured",
        unknownError: String = "Something went wrong",
        statusConnectedAs: @escaping @Sendable (String) -> String = { "Connected as \($0)" },
        httpError: @escaping @Sendable (Int) -> String = { "The host answered with an error (\($0))" }
    ) {
        self.statusDisconnected = statusDisconnected
        self.statusPending = statusPending
        self.statusConnected = statusConnected
        self.statusUnknown = statusUnknown
        self.notConnected = notConnected
        self.reconnectRequired = reconnectRequired
        self.workspaceNotReady = workspaceNotReady
        self.workspaceLimit = workspaceLimit
        self.connectPending = connectPending
        self.unreachable = unreachable
        self.unreadableReply = unreadableReply
        self.notConfigured = notConfigured
        self.unknownError = unknownError
        self.statusConnectedAs = statusConnectedAs
        self.httpError = httpError
    }
}
#endif
