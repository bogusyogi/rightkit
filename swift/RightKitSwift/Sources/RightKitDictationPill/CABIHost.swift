#if os(macOS)
import Foundation
import RightKitPillCABI

extension RightKitPillHost {
    /// A host that reads the stored C table (`RightKitPillCallbackTable`) at each call. A missing
    /// callback does nothing; missing queries answer: copy failed, generation -1, not stalled.
    public static func cCallbackTable() -> RightKitPillHost {
        RightKitPillHost(
            copyText: { text in text.withCString { rightkit_pill_callbacks_load().copy_text?($0) ?? 2 } == 0 },
            updateHistoryItem: { id, transcript in
                id.withCString { identifier in
                    transcript.withCString { text in
                        rightkit_pill_callbacks_load().update_history_item?(identifier, text)
                    }
                }
            },
            openHub: { rightkit_pill_callbacks_load().open_hub?($0) },
            dismissHint: { rightkit_pill_callbacks_load().dismiss_hint?() },
            setScreenshotDestination: { rightkit_pill_callbacks_load().set_screenshot_destination?($0) },
            log: { surface, message in
                surface.withCString { surfacePointer in
                    message.withCString { messagePointer in
                        rightkit_pill_callbacks_load().log?(surfacePointer, messagePointer)
                    }
                }
            },
            stopRecording: { rightkit_pill_callbacks_load().stop_recording?() },
            cancelProcessing: { rightkit_pill_callbacks_load().cancel_processing?() },
            startDictation: { rightkit_pill_callbacks_load().start_dictation?() },
            stopAndSend: { rightkit_pill_callbacks_load().stop_and_send?() },
            requestClipboardItems: { rightkit_pill_callbacks_load().request_clipboard_items?() },
            recoverTerminalError: { rightkit_pill_callbacks_load().recover_terminal_error?($0) },
            terminalErrorGeneration: { rightkit_pill_callbacks_load().terminal_error_generation?() ?? -1 },
            splashStalled: { (rightkit_pill_callbacks_load().splash_stalled?($0) ?? 0) != 0 },
            splashAction: { rightkit_pill_callbacks_load().splash_action?($0) },
            copyLast: { RightKitPillCopyLastResult(code: rightkit_pill_callbacks_load().copy_last?() ?? 2) },
            dismissClipboardGeneration: { rightkit_pill_callbacks_load().dismiss_clipboard?($0) },
            splashClosedGeneration: { rightkit_pill_callbacks_load().splash_closed?($0) }
        )
    }
}

/// The process host behind the exports that `RIGHTKIT_PILL_DEFINE_C_ABI` defines.
public enum RightKitPillCABIHost {
    private static let lock = NSLock()
    nonisolated(unsafe) private static var installed: (RightKitPillProcessHost, @Sendable (Int32) -> Int32)?

    /// `normalizeHint` maps a number from the C side to a hint id the app knows.
    public static func install(
        _ host: RightKitPillProcessHost, normalizeHint: @escaping @Sendable (Int32) -> Int32 = { $0 }
    ) {
        lock.lock()
        defer { lock.unlock() }
        installed = (host, normalizeHint)
    }

    private static var current: (RightKitPillProcessHost, @Sendable (Int32) -> Int32)? {
        lock.lock()
        defer { lock.unlock() }
        return installed
    }

    static var host: RightKitPillProcessHost? { current?.0 }

    static func setHint(_ id: Int32) {
        guard let (host, normalizeHint) = current else { return }
        host.setHint(normalizeHint(id))
    }
}

// Targets of the macro in RightKitPillCABI.h; the signatures must match it.

@_cdecl("rightkit_pill_abi_init")
public func rightKitPillABIInit() { RightKitPillCABIHost.host?.start() }

@_cdecl("rightkit_pill_abi_shutdown")
public func rightKitPillABIShutdown() { RightKitPillCABIHost.host?.shutdown() }

@_cdecl("rightkit_pill_abi_refresh_action_sound_settings")
public func rightKitPillABIRefreshActionSoundSettings() { RightKitPillCABIHost.host?.refreshActionSoundSettings() }

@_cdecl("rightkit_pill_abi_push_event")
public func rightKitPillABIPushEvent(_ kind: Int32, _ level: Double, _ cancellable: Bool, _ label: UnsafePointer<CChar>?) {
    RightKitPillCABIHost.host?.pushEvent(kind: kind, level: level, cancellable: cancellable, label: label)
}

@_cdecl("rightkit_pill_abi_reveal")
public func rightKitPillABIReveal() { RightKitPillCABIHost.host?.reveal() }

@_cdecl("rightkit_pill_abi_set_visible")
public func rightKitPillABISetVisible(_ visible: Bool) { RightKitPillCABIHost.host?.setVisible(visible) }

@_cdecl("rightkit_pill_abi_is_visible")
public func rightKitPillABIIsVisible() -> Bool { RightKitPillCABIHost.host?.isVisible() ?? false }

@_cdecl("rightkit_pill_abi_splash_handoff_active")
public func rightKitPillABISplashHandoffActive() -> Bool { RightKitPillCABIHost.host?.splashHandoffActive() ?? false }

@_cdecl("rightkit_pill_abi_splash_handoff_force_complete")
public func rightKitPillABISplashHandoffForceComplete(_ generation: UInt64) {
    RightKitPillCABIHost.host?.forceCompleteSplashHandoff(generation: generation)
}

@_cdecl("rightkit_pill_abi_set_clipboard_items")
public func rightKitPillABISetClipboardItems(_ json: UnsafePointer<CChar>?, _ mode: Int32, _ loaded: Bool, _ generation: UInt64) {
    RightKitPillCABIHost.host?.setClipboardItems(json: json, mode: mode, loaded: loaded, generation: generation)
}

@_cdecl("rightkit_pill_abi_close_clipboard")
public func rightKitPillABICloseClipboard(_ generation: UInt64) {
    RightKitPillCABIHost.host?.closeClipboard(generation: generation)
}

@_cdecl("rightkit_pill_abi_clipboard_visible")
public func rightKitPillABIClipboardVisible() -> Bool { RightKitPillCABIHost.host?.clipboardVisible() ?? false }

@_cdecl("rightkit_pill_abi_set_hint")
public func rightKitPillABISetHint(_ view: Int32) { RightKitPillCABIHost.setHint(view) }

@_cdecl("rightkit_pill_abi_splash_show")
public func rightKitPillABISplashShow(_ generation: UInt64) -> Bool {
    RightKitPillCABIHost.host?.splashShow(generation: generation) ?? false
}

@_cdecl("rightkit_pill_abi_splash_dismiss")
public func rightKitPillABISplashDismiss(_ generation: UInt64) -> Bool {
    RightKitPillCABIHost.host?.splashDismiss(generation: generation) ?? false
}

@_cdecl("rightkit_pill_abi_splash_fly_into_pill")
public func rightKitPillABISplashFlyIntoPill() { RightKitPillCABIHost.host?.splashFlyIntoPill() }

@_cdecl("rightkit_pill_abi_hub_animate_from_pill")
public func rightKitPillABIHubAnimateFromPill(_ window: UnsafeMutableRawPointer?) {
    RightKitPillCABIHost.host?.animateHubFromPill(window)
}

@_cdecl("rightkit_pill_abi_hub_animate_to_pill")
public func rightKitPillABIHubAnimateToPill(_ window: UnsafeMutableRawPointer?) {
    RightKitPillCABIHost.host?.animateHubToPill(window)
}
#endif
