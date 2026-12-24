#if os(iOS)
import Foundation
import RightKitStore
import UIKit

/// The system effects a dictation host runs for a finished transcript or a spoken command.
/// Status wording and telemetry stay with the host.
@available(iOSApplicationExtension, unavailable)
@MainActor
public enum DictationPlatformActions {
    /// Copies text that stays on this device. The fields carry the character count, session and
    /// pasteboard readback, never the text.
    public static func copyPrivately(
        _ text: String,
        sessionID: String,
        extraFields: [String: Any] = [:]
    ) -> (receipt: PasteboardWriteReceipt, fields: [String: Any]) {
        let receipt = UIPasteboard.general.setPrivateText(text)
        var fields = extraFields
        fields["chars"] = text.count
        fields["session_id"] = sessionID
        fields.merge(receipt.traceFields) { current, _ in current }
        return (receipt, fields)
    }

    /// Copies a transcript and records the outcome. Only a readback that matches counts as copied.
    public static func copyTranscript(
        _ text: String,
        sessionID: String,
        extraFields: [String: Any] = [:],
        record: (_ event: String, _ fields: [String: Any]) -> Void
    ) -> Bool {
        guard !text.isEmpty else { return false }
        let (receipt, fields) = copyPrivately(text, sessionID: sessionID, extraFields: extraFields)
        record(receipt.readbackMatches ? "clipboard_copied" : "clipboard_write_unconfirmed", fields)
        return receipt.readbackMatches
    }

    /// Copies the newest transcript on request. False when there is none to copy; nothing is
    /// written or recorded then.
    public static func copyLatest(
        _ text: String,
        sessionID: String,
        record: (_ event: String, _ fields: [String: Any]) -> Void
    ) -> Bool {
        guard !text.isEmpty else { return false }
        record("clipboard_copied", copyPrivately(text, sessionID: sessionID).fields)
        return true
    }

    /// `.settings` opens this app's page in Settings; other targets open their URL.
    public static func open(_ target: IOSOpenTarget, browserURL: URL) {
        let url: URL
        if target == .settings, let settingsURL = URL(string: UIApplication.openSettingsURLString) {
            url = settingsURL
        } else {
            url = target.url(browserURL: browserURL)
        }
        UIApplication.shared.open(url)
    }

    /// False when the name cannot form a Shortcuts URL. `completion` reports whether it opened.
    @discardableResult
    public static func runShortcut(
        named name: String,
        completion: @escaping @MainActor @Sendable (_ opened: Bool) -> Void
    ) -> Bool {
        guard let url = IOSVoiceCommandParser.shortcutURL(named: name) else { return false }
        UIApplication.shared.open(url, options: [:]) { opened in
            Task { @MainActor in completion(opened) }
        }
        return true
    }
}
#endif
