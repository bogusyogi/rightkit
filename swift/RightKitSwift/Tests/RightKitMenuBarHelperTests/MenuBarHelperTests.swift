#if os(macOS)
import AppKit
import Foundation
import RightKitActionChannel
import Testing
@testable import RightKitMenuBarHelper

@Suite struct MenuBarHelperTests {
    private func sampleConfiguration(
        states: [String] = ["idle", "recording"],
        initialState: String = "idle"
    ) -> RightKitMenuBarConfiguration {
        RightKitMenuBarConfiguration(
            tooltip: "Helper",
            menu: [
                .item(title: "Toggle", action: "toggle"),
                .separator,
                .item(title: "Quit", action: "quit"),
            ],
            leftClickAction: "toggle",
            states: states,
            initialState: initialState,
            stateNotificationName: "com.orthiclabs.tests.menubar.state",
            parentPIDEnvironmentKey: "RK_TEST_PARENT_PID",
            iconDirectory: "Icons",
            iconFileName: { state in "\(state).png" },
            socketName: "rk-test-menubar",
            serverRequirement: "identifier \"com.orthiclabs.tests\"",
            queueLabel: "com.orthiclabs.tests.menubar.actions",
            logPrefix: "[test-menubar]"
        )
    }

    @Test func configurationPreservesDefaultsAndMenuEntries() {
        let config = sampleConfiguration()
        #expect(config.tooltip == "Helper")
        #expect(config.leftClickAction == "toggle")
        #expect(config.states == ["idle", "recording"])
        #expect(config.initialState == "idle")
        #expect(config.iconSide == 18)
        #expect(config.readyAction == "helper_ready")
        #expect(config.heartbeatAction == "heartbeat")
        #expect(config.heartbeatInterval == 3)
        #expect(config.parentPollInterval == 2)
        #expect(config.iconFileName("idle") == "idle.png")
        #expect(config.iconFileName("recording") == "recording.png")
        #expect(config.menu.count == 3)

        if case let .item(title, action) = config.menu[0] {
            #expect(title == "Toggle")
            #expect(action == "toggle")
        } else {
            Issue.record("expected first entry to be .item")
        }
        if case .separator = config.menu[1] {
            // Expected.
        } else {
            Issue.record("expected second entry to be .separator")
        }
    }

    @MainActor
    @Test func delegateInitializesWithCustomConfiguration() {
        let config = RightKitMenuBarConfiguration(
            tooltip: "Custom",
            menu: [.item(title: "Open", action: "open")],
            leftClickAction: "open",
            states: ["ready", "busy"],
            initialState: "busy",
            stateNotificationName: "com.orthiclabs.tests.menubar.custom",
            parentPIDEnvironmentKey: "RK_CUSTOM_PID",
            iconDirectory: "CustomIcons",
            iconFileName: { "icon_\($0).png" },
            iconSide: 22,
            readyAction: "custom_ready",
            heartbeatAction: "custom_ping",
            heartbeatInterval: 5,
            parentPollInterval: 4,
            socketName: "rk-custom-menubar",
            serverRequirement: "identifier \"com.orthiclabs.custom\"",
            queueLabel: "com.orthiclabs.custom.actions",
            logPrefix: "[custom]"
        )
        #expect(config.iconSide == 22)
        #expect(config.readyAction == "custom_ready")
        #expect(config.heartbeatAction == "custom_ping")
        #expect(config.heartbeatInterval == 5)
        #expect(config.parentPollInterval == 4)
        #expect(config.iconFileName("busy") == "icon_busy.png")

        let delegate = RightKitMenuBarDelegate(config)
        #expect(delegate.responds(to: #selector(NSApplicationDelegate.applicationDidFinishLaunching(_:))))
    }
}
#endif
