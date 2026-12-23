import Foundation
import RightKitMeshLink

/// Receives one diagnostic event: a short name, a detail line and whether it is a failure.
public typealias MeshEventSink = @Sendable (_ event: String, _ detail: String, _ failed: Bool) -> Void

/// User-facing sentences used by the client. The host supplies every one of them, so RightKit holds no wording.
public struct MeshChatWording: Sendable {
    public let pairedLost: @Sendable (_ message: String) -> String
    public let peersUnreadable: @Sendable (_ detail: String) -> String
    public let notPaired: String
    public let undecodableAnswer: @Sendable (_ computerName: String) -> String
    public let startFailed: @Sendable (_ detail: String) -> String
    public let computerRefused: String
    public let receiveWriteFailed: String
    public let receiveUnreadable: String
    public let didNotArriveWhole: String
    public let nothingToSend: String
    public let textTooLong: String
    public let updateToReceiveFiles: String
    public let tooManyFiles: @Sendable (_ limit: Int) -> String
    public let tooBigToSendInOneGo: String
    public let tooBigOverRelay: String
    public let directDroppedTooBig: String
    public let readFailed: @Sendable (_ path: String) -> String
    public let changedWhileSending: @Sendable (_ path: String) -> String
    public let pictureUnreadable: String
    public let commandDidNotRun: String
    /// The account label shown for a Claude chat whose computer sent no account name.
    public let defaultAccount: String
    /// The sentence for a file that does not match the approval it was sent for.
    public let attachmentMismatch: String

    public init(
        pairedLost: @escaping @Sendable (_ message: String) -> String,
        peersUnreadable: @escaping @Sendable (_ detail: String) -> String,
        notPaired: String,
        undecodableAnswer: @escaping @Sendable (_ computerName: String) -> String,
        startFailed: @escaping @Sendable (_ detail: String) -> String,
        computerRefused: String,
        receiveWriteFailed: String,
        receiveUnreadable: String,
        didNotArriveWhole: String,
        nothingToSend: String,
        textTooLong: String,
        updateToReceiveFiles: String,
        tooManyFiles: @escaping @Sendable (_ limit: Int) -> String,
        tooBigToSendInOneGo: String,
        tooBigOverRelay: String,
        directDroppedTooBig: String,
        readFailed: @escaping @Sendable (_ path: String) -> String,
        changedWhileSending: @escaping @Sendable (_ path: String) -> String,
        pictureUnreadable: String,
        commandDidNotRun: String,
        defaultAccount: String,
        attachmentMismatch: String
    ) {
        self.pairedLost = pairedLost
        self.peersUnreadable = peersUnreadable
        self.notPaired = notPaired
        self.undecodableAnswer = undecodableAnswer
        self.startFailed = startFailed
        self.computerRefused = computerRefused
        self.receiveWriteFailed = receiveWriteFailed
        self.receiveUnreadable = receiveUnreadable
        self.didNotArriveWhole = didNotArriveWhole
        self.nothingToSend = nothingToSend
        self.textTooLong = textTooLong
        self.updateToReceiveFiles = updateToReceiveFiles
        self.tooManyFiles = tooManyFiles
        self.tooBigToSendInOneGo = tooBigToSendInOneGo
        self.tooBigOverRelay = tooBigOverRelay
        self.directDroppedTooBig = directDroppedTooBig
        self.readFailed = readFailed
        self.changedWhileSending = changedWhileSending
        self.pictureUnreadable = pictureUnreadable
        self.commandDidNotRun = commandDidNotRun
        self.defaultAccount = defaultAccount
        self.attachmentMismatch = attachmentMismatch
    }
}

/// Everything a host decides for the client: where state lives, the Keychain service, the protocol names,
/// the phone's name, the reply-notification switch, the log sink and the wording.
public struct MeshChatConfiguration: Sendable {
    public let stateDirectory: URL
    public let relayURL: URL?
    public let deviceName: @Sendable () async -> String
    public let keychainService: String
    public let pairingALPN: String
    public let phoneALPN: String
    public let uriSchemes: [String]
    public let appVersion: String
    public let replyNotificationsOn: @Sendable () -> Bool
    public let log: MeshEventSink
    public let wording: MeshChatWording

    public init(
        stateDirectory: URL,
        relayURL: URL? = nil,
        deviceName: @escaping @Sendable () async -> String,
        keychainService: String,
        pairingALPN: String,
        phoneALPN: String,
        uriSchemes: [String] = [],
        appVersion: String,
        replyNotificationsOn: @escaping @Sendable () -> Bool,
        log: @escaping MeshEventSink,
        wording: MeshChatWording
    ) {
        self.stateDirectory = stateDirectory
        self.relayURL = relayURL
        self.deviceName = deviceName
        self.keychainService = keychainService
        self.pairingALPN = pairingALPN
        self.phoneALPN = phoneALPN
        self.uriSchemes = uriSchemes
        self.appVersion = appVersion
        self.replyNotificationsOn = replyNotificationsOn
        self.log = log
        self.wording = wording
    }
}

/// Diagnostic text for the log lines: short ids, error descriptions and the known error codes.
public enum MeshLogText {
    public static func short(_ id: String) -> String { String(id.prefix(8)) }

    public static func describe(_ error: Error) -> String {
        switch error {
        case let error as MeshLinkError:
            return "code=\(code(error.code)) retryable=\(error.retryable)"
        case let error as ChatError:
            return "code=\(code(error.code)) retryable=\(error.retryable) from=computer"
        case is CancellationError:
            return "code=cancelled"
        case is DecodingError:
            return "code=undecodable_answer"
        default:
            let ns = error as NSError
            return "domain=\(ns.domain == NSURLErrorDomain || ns.domain == NSPOSIXErrorDomain || ns.domain == NSOSStatusErrorDomain ? ns.domain : "other") code=\(ns.code)"
        }
    }

    public static func code(_ text: String) -> String { knownCodes.contains(text) ? text : "other" }

    private static let knownCodes: Set<String> = ["act_in_progress", "approval_changed", "relay_expired", "target_lost", "unknown_device", "profile_off", "agent_actions_off", "agent_off", "ask_failed", "ask_queue_full", "ask_timeout", "assistant_google_off", "denied", "empty_answer", "key_not_enrolled", "no_host", "phone_off", "remote_off", "cancelled", "internal", "read_failed", "too_big_over_relay", "unsupported", "write_failed", "chat_bridge_unavailable", "chat_unavailable", "clock_rolled_back", "closed", "code_mismatch", "connect", "expired", "failed", "forbidden", "host_unreachable", "identity", "invalid_params", "invalid_relay", "invalid_request", "invalid_uri", "join_unavailable", "journal_unavailable", "keychain", "malformed", "mesh_off", "mesh_unavailable", "no_answer", "no_code", "not_authorized", "not_found", "not_granted", "not_paired", "not_started", "offline", "panic", "pin_mismatch", "refused", "request_failed", "revoked", "session_ended", "signature_invalid", "state_unavailable", "store", "timeout", "too_large", "unavailable", "undecodable_answer", "unknown_device", "unknown_message", "unknown_method", "unknown_pairing", "unknown_sender"]
}
