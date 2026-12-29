import Foundation
import RightKitEngineClient
import RightKitHub
import Testing
@testable import RightKitHubQA

@Suite struct HubQATests {
    @Test func qaEngineClientRoutesHandlersRecordsCallsAndEnforcesLifecycle() async throws {
        let client = QAEngineClient(lifecycle: .ready)
        client.respond(to: "ping", json: #"{"ok":true}"#)
        client.respond(to: "echo") { params in params }

        let pingData = try await client.call("ping", params: Data("{}".utf8))
        #expect(String(decoding: pingData, as: UTF8.self) == #"{"ok":true}"#)

        let echoData = try await client.call("echo", params: Data("hello".utf8))
        #expect(String(decoding: echoData, as: UTF8.self) == "hello")
        #expect(client.recordedCalls() == ["ping", "echo"])

        do {
            _ = try await client.call("missing", params: Data())
            Issue.record("expected method_not_found")
        } catch let error as EngineError {
            #expect(error.code == "method_not_found")
            #expect(!error.retryable)
        }

        // Lifecycle transitions gate calls and distinguish retryable vs non-retryable.
        client.setLifecycle(.recovering)
        do {
            _ = try await client.call("ping", params: Data())
            Issue.record("expected engine_unavailable while recovering")
        } catch let error as EngineError {
            #expect(error.code == "engine_unavailable")
            #expect(error.retryable)
        }

        client.setLifecycle(.down)
        do {
            _ = try await client.call("ping", params: Data())
            Issue.record("expected engine_unavailable while down")
        } catch let error as EngineError {
            #expect(error.code == "engine_unavailable")
            #expect(!error.retryable)
        }
    }

    @Test func qaEngineClientFiltersSubscribedTopicsAndPublishesLifecycle() async throws {
        let client = QAEngineClient(lifecycle: .booting)
        let events = client.subscribe(["settings"])
        let lifecycleStream = client.lifecycle

        var lifecycleIterator = lifecycleStream.makeAsyncIterator()
        let firstState = await lifecycleIterator.next()
        #expect(firstState == .booting)

        client.setLifecycle(.ready)
        let secondState = await lifecycleIterator.next()
        #expect(secondState == .ready)

        client.emit(topic: "other", json: #"{"ignored":1}"#)
        client.emit(topic: "settings", json: #"{"keys":["a"]}"#)

        var eventIterator = events.makeAsyncIterator()
        let received = try await eventIterator.next()
        #expect(received?.topic == "settings")
        #expect(received.map { String(decoding: $0.payload, as: UTF8.self) } == #"{"keys":["a"]}"#)
    }

    @Test func recordingPlatformServicesRecordsCallsAndManagesInMemoryState() async throws {
        let services = RecordingPlatformServices(
            permissions: [HubPermission.notifications: .granted],
            chosenFolder: "/tmp/picked",
            chosenApp: HubChosenApp(id: "com.example.app", name: "App"),
            chosenFiles: ["/tmp/a.txt", "/tmp/b.txt"]
        )

        #expect(await services.permissionStatus(HubPermission.notifications) == .granted)
        #expect(await services.permissionStatus("unknown") == .unsupported)
        #expect(try await services.requestPermission(HubPermission.notifications) == .granted)

        #expect(try await services.readClipboardText() == nil)
        try await services.writeClipboardText("copied")
        #expect(try await services.readClipboardText() == "copied")

        #expect(try await !services.isLaunchAtLoginEnabled())
        try await services.setLaunchAtLogin(true)
        #expect(try await services.isLaunchAtLoginEnabled())

        try await services.revealFile("/tmp/a.txt")
        try await services.openURL(URL(string: "https://example.com")!)
        try await services.moveToTrash("/tmp/old.txt")
        try await services.postNotification(HubNotification(title: "Done"))
        try await services.setTrayPresence(HubTrayPresence(symbol: "bolt"))
        #expect(try await services.claimSingleInstance("hub.qa"))
        #expect(try await services.chooseFolder(prompt: "Pick", startingAt: nil) == "/tmp/picked")
        #expect(try await services.chooseFiles(multiple: false) == ["/tmp/a.txt"])
        #expect(try await services.chooseFiles(multiple: true) == ["/tmp/a.txt", "/tmp/b.txt"])
        #expect(try await services.chooseApp(prompt: "Pick app", button: "Choose") == HubChosenApp(id: "com.example.app", name: "App"))

        services.activateTray()
        var trayIterator = services.trayActivations.makeAsyncIterator()
        let activated: Void? = await trayIterator.next()
        #expect(activated != nil)

        let calls = services.recordedCalls()
        #expect(calls.contains("revealFile /tmp/a.txt"))
        #expect(calls.contains("openURL https://example.com"))
        #expect(calls.contains("moveToTrash /tmp/old.txt"))
        #expect(calls.contains("postNotification Done"))
        #expect(calls.contains("setTrayPresence bolt"))
    }

    @Test func inMemorySettingsStoreFiltersReadsAndNotifiesObservers() async throws {
        let store = InMemorySettingsStore(values: ["a": .bool(true), "b": .string("hi")])
        let all = try await store.get([])
        #expect(all.count == 2)
        let subset = try await store.get(["a"])
        #expect(subset == ["a": .bool(true)])

        let stream = store.observe()
        try await store.set("b", .string("updated"))
        #expect(try await store.get(["b"]) == ["b": .string("updated")])

        var iterator = stream.makeAsyncIterator()
        let changed = await iterator.next()
        #expect(changed == ["b"])
    }

    @MainActor
    @Test func hubQAHelpersProvideDeterministicFixturesAndSections() {
        #expect(HubQA.initialSelection(environment: [:]) == nil)
        #expect(HubQA.initialSelection(environment: [HubQA.sectionEnvironmentKey: "qa-settings"]) == "qa-settings")

        let series = HubQA.sampleSeries(capacity: 120, count: 90)
        #expect(series.capacity == 120)
        #expect(series.samples.count == 90)
        #expect(series.samples[16].value == nil)
        #expect(series.samples[33].value == nil)
        #expect(series.samples[0].value != nil)

        let sections = HubQA.sections()
        #expect(sections.map { $0.id } == ["qa-gallery", "qa-settings"])
        #expect(!sections[0].searchEntries.isEmpty)
        #expect(!sections[1].settings.isEmpty)

        let context = HubQA.context()
        #expect(context.toasts.toasts.isEmpty)
    }
}
