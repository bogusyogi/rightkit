import Foundation

/// The owner-only settings and commands of the remote gateway, as `rightkit-remote-gateway` lists them.
/// The tests compare these with the gateway's sources.
public enum RemoteGatewayPolicy {
    /// Settings no command may `set`; they change only after an owner check.
    public static let protectedKeys: Set<String> = [
        "chatUnlock", "chatUnlockMinutes", "ownerCheck", "remoteBlockedApps", "agentActions", "agentRoute",
        "agentFallbackRoute", "agentCliPath", "agentBrowser", "agentBrowserSessionMinutes", "agentMemory",
        "remoteLaunch", "remoteMedia", "remoteFormFill", "remoteFormFillStanding", "remoteFormFillProfile",
        "remoteScreenObserve", "remoteScreenAct", "remoteScreenDisclosure", "remoteTerminals",
        "agentRequests", "remoteTermStanding", "remoteFilesWrite", "remoteTools", "remoteRoots",
        "remoteGateway", "remoteChatRead", "phoneChatReadAll", "remoteDocs", "remoteReadMaxBytes",
        "remoteFindMaxResults", "remoteChatReadMaxTurns", "remoteChatReadMaxBytes", "remoteImageMaxBytes",
        "remoteDocsMaxBytes", "remoteTermAllow", "remoteTermDeny", "remoteClipboard", "remoteReadOnly",
        "ledgerTranscriptSearch", "ledgerTranscriptShare", "assistantGoogle", "assistant", "profile",
        "profileHealth", "profileMoney", "sync", "syncDeadman", "transcriptArchive",
        "assistantGoogleWrite", "assistantPresence",
        "assistantRecentInputSeconds", "assistantEscalateSeconds", "assistantQuietHours",
        "assistantModelCallsPerDay", "agentForeground", "agentForegroundMode", "agentForegroundSeconds",
        "agentForegroundIdleSeconds", "agentSpecialists", "agentMemoryScoped", "ruleDeviceConfirm",
        "safetyRecheck", "workLinks",
    ]

    /// Any key under one of these is protected, so a later addition is protected by default.
    public static let protectedPrefixes = ["remoteFormFill", "remoteScreen", "agentDomains"]

    /// Commands that delete data, change an account or the privileged helper, install or undo an update
    /// or quit: they arrive signed.
    public static let ownerCommands: Set<String> = [
        "forgetClaudeAccount", "signOut", "forgetReading", "clipboardClear", "helperEnable",
        "helperDisable", "installUpdate", "restorePrevious", "quit", "signOwnerChallenge",
    ]

    /// Commands that are the owner's only for the ids listed.
    public static let ownerTargets: [String: Set<String>] = ["permissionRequest": ["helper"]]
}

#if os(macOS)
extension HostCommandRules {
    /// The ``RemoteGatewayPolicy`` lists, with the keys and prefixes a host lets an unsigned command set.
    public static func remoteGateway(userSettable: Set<String>, userSettablePrefixes: [String]) -> HostCommandRules {
        HostCommandRules(
            ownerCommands: RemoteGatewayPolicy.ownerCommands, ownerTargets: RemoteGatewayPolicy.ownerTargets,
            protectedKeys: RemoteGatewayPolicy.protectedKeys,
            protectedPrefixes: RemoteGatewayPolicy.protectedPrefixes,
            userSettable: userSettable, userSettablePrefixes: userSettablePrefixes)
    }
}
#endif
