import Foundation
import Observation
import RightKitEngineClient

public struct MemorySyncFamilyOutcome: Decodable, Sendable, Identifiable {
    public let family: String
    public let outcome: String

    public var id: String { family }
}

public struct MemorySyncLease: Decodable, Sendable {
    public let state: String
    public let epoch: Int
    public let holder: String?
}

public struct MemorySyncConsentRequest: Decodable, Sendable, Identifiable {
    public let family: String
    public let from: String
    public let to: String

    public var id: String { family }
}

public struct MemorySyncStatus: Decodable, Sendable {
    public let enabled: Bool
    public let keyEnrolled: Bool
    /// The key held here is older than one another computer has sealed records with.
    public let keyOutOfDate: Bool?
    public let families: [MemorySyncFamilyOutcome]
    public let lease: MemorySyncLease?
    public let consent: [MemorySyncConsentRequest]
    public let lastError: String?
}

public struct MemorySyncKeyRequested: Decodable, Sendable {
    public let code: String
}

public struct MemorySyncKeyAccepted: Decodable, Sendable {
    public let installed: Bool?
    public let pending: Bool?
}

public struct MemorySyncAsking: Decodable, Sendable {
    public let label: String?
    public let device: String
    public let code: String
}

/// What became of the revoked computer's copy. The key is rotated in every case.
public enum MemorySyncRevokeOutcome: Sendable, Equatable {
    /// The computer answered that it erased its copy.
    case notified
    /// It did not answer. An older host, which does not say whether a notice was saved, reports this too.
    case notAnswered
    /// It did not answer and no complete erase notice was saved for it, so it was not told to erase.
    /// `olderKeysMissing`: this computer cannot read every older key, so one that was approved earlier has to revoke it.
    case notTold(olderKeysMissing: Bool)
}

public struct MemorySyncRevoked: Decodable, Sendable {
    public let notified: Bool
    public let published: Bool?
    public let olderKeysMissing: Bool?

    public var outcome: MemorySyncRevokeOutcome {
        if notified { return .notified }
        if published == false { return .notTold(olderKeysMissing: olderKeysMissing == true) }
        return .notAnswered
    }
}

public struct MemorySyncComputer: Decodable, Sendable, Identifiable {
    public let deviceId: String
    public let name: String
    public let platform: String

    public var id: String { deviceId }
}

public struct MemorySyncComputers: Decodable, Sendable {
    public let devices: [MemorySyncComputer]
}

public struct MemorySyncDeviceParams: Encodable, Sendable {
    public let device: String

    public init(device: String) {
        self.device = device
    }
}

public struct MemorySyncCodeParams: Encodable, Sendable {
    public let typedCode: String

    public init(typedCode: String) {
        self.typedCode = typedCode
    }
}

public struct MemorySyncConsentParams: Encodable, Sendable {
    public let family: String
    public let to: String

    public init(family: String, to: String) {
        self.family = family
        self.to = to
    }
}

/// The key-create command with `replace`: a new key for an account whose old one is lost.
private struct MemorySyncReplaceParams: Encodable, Sendable {
    let replace = true
}

/// The engine command names the sync flow uses. The host app supplies them.
public struct MemorySyncMethods: Sendable {
    public let status: String
    public let devices: String
    public let keyCreate: String
    public let keyRequest: String
    public let keyAccept: String
    public let keyShow: String
    public let keyApprove: String
    public let consent: String
    public let revoke: String

    public init(
        status: String, devices: String, keyCreate: String, keyRequest: String, keyAccept: String,
        keyShow: String, keyApprove: String, consent: String, revoke: String
    ) {
        self.status = status
        self.devices = devices
        self.keyCreate = keyCreate
        self.keyRequest = keyRequest
        self.keyAccept = keyAccept
        self.keyShow = keyShow
        self.keyApprove = keyApprove
        self.consent = consent
        self.revoke = revoke
    }
}

/// The sentences the sync flow shows after each step. The host app supplies them.
public struct MemorySyncNotes: Sendable {
    public let keyMade: String
    public let keyInstalled: String
    public let keyNotTypedYet: String
    public let approved: String
    public let revokeNotified: String
    public let revokeNotAnswered: String

    public init(
        keyMade: String, keyInstalled: String, keyNotTypedYet: String,
        approved: String, revokeNotified: String, revokeNotAnswered: String
    ) {
        self.keyMade = keyMade
        self.keyInstalled = keyInstalled
        self.keyNotTypedYet = keyNotTypedYet
        self.approved = approved
        self.revokeNotified = revokeNotified
        self.revokeNotAnswered = revokeNotAnswered
    }
}

@MainActor
@Observable
public final class MemorySyncModel {
    private let engine: any EngineClient
    private let methods: MemorySyncMethods
    private let notes: MemorySyncNotes

    public private(set) var status: MemorySyncStatus?
    public private(set) var error: String?
    public private(set) var note: String? {
        didSet { revokeOutcome = nil }
    }
    /// The outcome of the last revoke, while `note` is still the one it left.
    public private(set) var revokeOutcome: MemorySyncRevokeOutcome?
    public private(set) var computers: [MemorySyncComputer] = []
    public private(set) var busy = false
    public private(set) var myCode: String?
    /// True once `makeKey` was refused because another computer made the key. Only then offer `replaceKey`, behind a
    /// confirmation. The next status read drops it, since the account or the key may have changed.
    public private(set) var keyElsewhere = false
    public private(set) var asking: MemorySyncAsking?
    public var device = ""
    public var typed = ""

    public init(engine: any EngineClient, methods: MemorySyncMethods, notes: MemorySyncNotes) {
        self.engine = engine
        self.methods = methods
        self.notes = notes
    }

    public func load() async {
        do {
            status = try await engine.call(methods.status, EngineEmpty(), as: MemorySyncStatus.self, timeout: .seconds(10))
            keyElsewhere = false
            let list = try? await engine.call(methods.devices, EngineEmpty(), as: MemorySyncComputers.self, timeout: .seconds(10))
            computers = (list?.devices ?? []).filter { $0.platform != "ios" && $0.platform != "android" }
            error = nil
        } catch {
            self.error = memoryErrorText(error)
        }
    }

    private func attempt(_ work: () async throws -> Void) async {
        busy = true
        defer { busy = false }
        do {
            try await work()
            error = nil
        } catch {
            self.error = memoryErrorText(error)
        }
    }

    public func makeKey() async {
        guard !busy else { return }
        await attempt {
            do {
                // The engine reads Drive before it makes a key.
                _ = try await engine.call(methods.keyCreate, EngineEmpty(), as: MemoryJSON.self, timeout: .seconds(60))
            } catch let failure as EngineError where failure.code == "sync_key_elsewhere" {
                keyElsewhere = true
                throw failure
            }
            note = notes.keyMade
            await load()
        }
    }

    /// Makes a new key although another computer made one. Call it only after the owner confirmed that the old key is lost.
    /// Does nothing unless `keyElsewhere`.
    public func replaceKey() async {
        guard keyElsewhere, !busy else { return }
        await attempt {
            // The engine reads every record already in Drive before it makes the key.
            _ = try await engine.call(methods.keyCreate, MemorySyncReplaceParams(), as: MemoryJSON.self, timeout: .seconds(300))
            keyElsewhere = false
            note = notes.keyMade
            await load()
        }
    }

    public func requestKey() async {
        let chosen = device
        await attempt {
            let asked = try await engine.call(
                methods.keyRequest, MemorySyncDeviceParams(device: chosen), as: MemorySyncKeyRequested.self, timeout: .seconds(60)
            )
            myCode = asked.code
        }
    }

    public func finishKey() async {
        let code = typed
        await attempt {
            let done = try await engine.call(
                methods.keyAccept, MemorySyncCodeParams(typedCode: code), as: MemorySyncKeyAccepted.self, timeout: .seconds(60)
            )
            if done.installed == true {
                note = notes.keyInstalled
                myCode = nil
                typed = ""
                await load()
            } else {
                note = notes.keyNotTypedYet
            }
        }
    }

    public func checkAsking() async {
        await attempt {
            asking = try await engine.call(methods.keyShow, EngineEmpty(), as: MemorySyncAsking.self, timeout: .seconds(10))
        }
    }

    public func approve() async {
        let code = typed
        await attempt {
            _ = try await engine.call(
                methods.keyApprove, MemorySyncCodeParams(typedCode: code), as: MemoryJSON.self, timeout: .seconds(20)
            )
            note = notes.approved
            asking = nil
            typed = ""
        }
    }

    public func consent(_ request: MemorySyncConsentRequest) async {
        await attempt {
            _ = try await engine.call(
                methods.consent, MemorySyncConsentParams(family: request.family, to: request.to),
                as: MemoryJSON.self, timeout: .seconds(20)
            )
            await load()
        }
    }

    public func revoke() async {
        let chosen = device
        await attempt {
            let done = try await engine.call(
                methods.revoke, MemorySyncDeviceParams(device: chosen), as: MemorySyncRevoked.self, timeout: .seconds(90)
            )
            note = done.notified ? notes.revokeNotified : notes.revokeNotAnswered
            revokeOutcome = done.outcome
            await load()
        }
    }
}
