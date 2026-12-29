// The SwiftUI-facing face of iCloud sync: UI state, the Mac hand-off wiring into the host queue and the
// local-mutation trigger over RightKitCloudSync's coordinator, engine, triggers and silent push. Sync is
// OFF by default; with it off nothing leaves the device.

#if os(iOS)
import Combine
import Foundation
import RightKitCloudSync
import UIKit

public enum ICloudSyncState: Equatable, Sendable {
    case off
    case syncing
    case ready
    case unavailable(String)
}

@MainActor
public final class ICloudSyncModel: ObservableObject {
    @Published public private(set) var state: ICloudSyncState
    @Published public private(set) var macRegistered: Bool
    @Published public private(set) var lastSyncAt: Date?
    @Published public private(set) var isEnabled: Bool

    private let defaults: UserDefaults
    private let host: any IngestSyncHost
    private let configuration: IngestSyncConfiguration
    private let bridge: IngestSyncBridge
    private let runner: IngestSyncRunner
    private let coordinator: CloudSyncCoordinator
    private let enabledStore: any SyncEnabledStoring
    private let push: CloudSyncPush
    private var triggers: CloudSyncTriggerSources?
    private var bag = Set<AnyCancellable>()
    private var installed = false

    public init(
        host: any IngestSyncHost,
        configuration: IngestSyncConfiguration,
        directory: URL,
        defaults: UserDefaults = .standard,
        transport: (any SyncTransport)? = nil,
        enabledStore: (any SyncEnabledStoring)? = nil,
        deviceName: String? = nil
    ) {
        self.host = host
        self.configuration = configuration
        self.defaults = defaults
        let enabledStore = enabledStore
            ?? UserDefaultsSyncEnabledStore(key: configuration.enabledDefaultsKey, defaults: defaults)
        self.enabledStore = enabledStore
        let ledgerStore = IngestSyncLedgerStore(directory: directory, fileName: configuration.ledgerFileName)
        let deviceKey = configuration.deviceIDDefaultsKey
        let bridge = IngestSyncBridge(
            host: host, ledgerStore: ledgerStore,
            deviceID: {
                if let existing = defaults.string(forKey: deviceKey) { return existing }
                let created = IngestCloud.newID()
                defaults.set(created, forKey: deviceKey)
                return created
            }
        )
        self.bridge = bridge
        let transport = transport ?? CloudKitSyncTransport(
            containerIdentifier: configuration.containerIdentifier,
            zoneName: configuration.zoneName,
            subscriptionID: configuration.subscriptionID
        )
        // Callbacks hop to the main actor through a weak box: the runner is built
        // before `self` is fully initialised.
        let box = WeakBox<ICloudSyncModel>()
        self.runner = IngestSyncRunner(
            transport: transport,
            bridge: bridge,
            directory: directory,
            stateFileName: configuration.stateFileName,
            enabledStore: enabledStore,
            deviceName: deviceName ?? configuration.deviceName ?? UIDevice.current.name,
            messages: configuration.messages,
            report: { report in Task { @MainActor in box.value?.handle(report) } },
            catchUp: { Task { @MainActor in _ = await box.value?.request(.localMutation) } }
        )
        self.coordinator = CloudSyncCoordinator(runner: runner, enabledStore: enabledStore)
        self.push = CloudSyncPush(
            containerIdentifier: configuration.containerIdentifier,
            subscriptionID: configuration.subscriptionID,
            zoneName: configuration.zoneName
        )
        let enabled = enabledStore.isEnabled
        self.isEnabled = enabled
        self.state = enabled ? .ready : .off
        self.macRegistered = ledgerStore.ledger.hasRegisteredMac
        box.value = self
    }

    public var deviceID: String { bridge.deviceID() }
    /// True once a Mac device record is in the ledger (Mac routing precondition).
    public var ledgerHasMac: Bool { bridge.ledger.hasRegisteredMac }

    // MARK: - Wiring

    /// Call once at launch. Connects the queue's Mac hand-off and the triggers.
    /// Safe to call when sync is off: nothing touches the network.
    public func install() {
        guard !installed else { return }
        installed = true
        host.connectMacQueue(
            dispatchWithRequestID: { [weak self] jobID, requestID, input, createdAt in
                guard let self else { return .unavailable(.syncOff) }
                return await self.dispatch(jobID: jobID, requestID: requestID, input: input, createdAt: createdAt)
            },
            cancel: { [weak self] requestID in
                guard let self else { return }
                Task { await self.cancelRemote(requestID: requestID) }
            }
        )
        host.syncLibraryChanges
            .dropFirst()
            .debounce(for: .seconds(2), scheduler: DispatchQueue.main)
            .sink { [weak self] _ in Task { @MainActor in _ = await self?.request(.localMutation) } }
            .store(in: &bag)
        let sources = CloudSyncTriggerSources(
            coordinator: coordinator,
            registerForRemoteNotifications: { Task { @MainActor in UIApplication.shared.registerForRemoteNotifications() } }
        )
        triggers = sources
        Task {
            await sources.install()
            if self.isEnabled { _ = await self.request(.launch) }
        }
    }

    public func setEnabled(_ value: Bool) async {
        guard value != isEnabled else { return }
        isEnabled = value
        state = value ? .syncing : .off
        await coordinator.setEnabled(value)
        if !value { state = .off }
    }

    /// Silent CloudKit push (a Mac reporting progress / a finished transcript).
    public func handleRemoteNotification(_ userInfo: [AnyHashable: Any]) async -> UIBackgroundFetchResult {
        switch await push.handle(userInfo: userInfo, coordinator: coordinator) {
        case .newData: return .newData
        case .noData: return .noData
        case .failed: return .failed
        }
    }

    // MARK: - Sync

    @discardableResult
    public func request(_ trigger: SyncTrigger) async -> SyncResult {
        let result = await coordinator.request(trigger)
        apply(result)
        return result
    }

    private func handle(_ report: SyncPassReport) {
        guard isEnabled else { return }
        switch report {
        case .started: state = .syncing
        case .finished(let result): apply(result)
        }
    }

    private func apply(_ result: SyncResult) {
        // OFF is a hard fence: a late result must not rehydrate UI.
        guard isEnabled else { return }
        switch result.status {
        case .ready:
            state = .ready
            lastSyncAt = Date()
        case .unavailable(let message):
            state = .unavailable(message)
        case .disabled:
            break
        }
        macRegistered = bridge.ledger.hasRegisteredMac
    }

    // MARK: - Mac hand-off

    /// Queue a Mac-bound job. Returns the specific reason when it cannot.
    /// When `requestID` is supplied (pre-persisted before dispatch), looks up the existing remote
    /// record first so recovery adopts remote state instead of creating a duplicate request.
    public func dispatch(
        jobID: UUID,
        requestID: String? = nil,
        input: String,
        createdAt: Date
    ) async -> MacQueueOutcome {
        guard isEnabled else { return .unavailable(.syncOff) }
        // First use: learn whether a Mac is registered before judging.
        if !bridge.ledger.hasSynced { await request(.submit) }
        let messages = configuration.messages
        do {
            switch try await runner.accountState() {
            case .available: break
            case .noAccount: return .unavailable(.iCloudUnavailable(messages.noAccount))
            case .restricted: return .unavailable(.iCloudUnavailable(messages.restricted))
            case .couldNotDetermine: return .unavailable(.iCloudUnavailable(messages.undetermined))
            case .temporarilyUnavailable: return .unavailable(.iCloudUnavailable(messages.temporarilyUnavailable))
            }
        } catch {
            return .unavailable(.iCloudUnavailable(messages.unavailable))
        }
        guard bridge.ledger.hasRegisteredMac else { return .unavailable(.noMacRegistered) }
        let payload = MacRouting.request(id: requestID, input: input, createdAt: createdAt, deviceID: deviceID)
        let resolved: QueueRequestPayload
        do {
            resolved = try await runner.submitOrAdopt(payload, lookupExisting: requestID != nil)
        } catch {
            return .unavailable(.queueFailed(messages.failure(for: error)))
        }
        try? bridge.ledgerStore.mutate {
            $0.requestJobs[resolved.id] = jobID
            $0.requestStatus[resolved.id] = resolved.status
            if resolved.status == .done, let itemID = resolved.itemID {
                $0.requestItem[resolved.id] = itemID
            }
        }
        if resolved.status != .queued {
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.host.applyMacStatus(
                    requestID: resolved.id,
                    status: resolved.status,
                    detail: resolved.statusDetail
                )
                if resolved.status == .done {
                    let snapshot = await self.runner.snapshot
                    let tombstones = snapshot.map { Set($0.tombstones.keys) } ?? []
                    self.bridge.reconcileMacCompletions(tombstones: tombstones)
                }
            }
        }
        return .queued(requestID: resolved.id)
    }

    public func cancelRemote(requestID: String) async {
        guard isEnabled else { return }
        try? await runner.cancel(requestID: requestID)
    }
}

private final class WeakBox<T: AnyObject>: @unchecked Sendable {
    weak var value: T?
}
#endif
