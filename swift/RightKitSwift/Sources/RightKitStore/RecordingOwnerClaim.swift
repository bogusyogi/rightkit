import Foundation

public enum RecordingOwnerClaimError: Error, Equatable, Sendable {
    case heldByAnotherOwner(String)
    case unavailable
}

/// This process's claim on the single recording lease shared through an App Group.
public struct RecordingOwnerClaim: Sendable {
    private let configuration: AppGroupConfiguration
    private let keys: AppGroupOwnerLeaseKeys
    private let ttl: TimeInterval
    public let owner: String
    private let record: @Sendable (String, [String: Any]) -> Void

    public init(configuration: AppGroupConfiguration, ttl: TimeInterval, owner: String,
                keys: AppGroupOwnerLeaseKeys = .init(),
                record: @escaping @Sendable (String, [String: Any]) -> Void = { _, _ in }) {
        var configuration = configuration
        configuration.report = { event in
            switch event {
            case let .lockOpenFallback(errno):
                record("app_group_lock_open_fallback", ["errno": Int(errno)])
            case let .lockAcquireFailed(reason, errno, waitedMilliseconds):
                record("app_group_lock_acquire_failed", [
                    "reason": reason, "errno": Int(errno), "waited_ms": waitedMilliseconds,
                ])
            case let .lockTimeout(waitedMilliseconds):
                record("app_group_lock_timeout", ["waited_ms": waitedMilliseconds])
            case let .persistenceFailed(key):
                record("app_group_persistence_failed", ["key": key])
            case let .commandSubmitFailed(requestID):
                record("app_group_command_submit_failed", ["request_id": requestID.uuidString])
            case let .commandAcknowledgeFailed(requestIDs):
                record("app_group_command_acknowledge_failed", [
                    "request_ids": requestIDs.map(\.uuidString).joined(separator: ","),
                ])
            }
        }
        self.configuration = configuration
        self.ttl = ttl
        self.owner = owner
        self.keys = keys
        self.record = record
    }

    /// Renews this process's lease for the session, or claims it. Verifies what was stored.
    @discardableResult
    public func claim(sessionID: String?) throws -> AppGroupOwnerLease {
        guard let sessionID, !sessionID.isEmpty else {
            record("record_owner_claim_failed", [
                "reason": "missing_session_id",
                "owner": owner,
            ])
            throw RecordingOwnerClaimError.unavailable
        }
        let now = Date()
        do {
            let current = AppGroupOwnerLease.load(configuration, keys: keys)
            if let current, current.owner == owner, current.sessionID == sessionID {
                _ = try current.renew(configuration, now: now, keys: keys)
            } else {
                _ = try AppGroupOwnerLease.claim(
                    configuration,
                    owner: owner,
                    sessionID: sessionID,
                    now: now,
                    ttl: ttl,
                    keys: keys
                )
            }
            guard let stored = AppGroupOwnerLease.load(configuration, keys: keys),
                  stored.owner == owner,
                  stored.sessionID == sessionID,
                  stored.isLive(at: now, ttl: ttl) else {
                throw AppGroupStoreError.persistenceFailed(key: keys.record)
            }
            return stored
        } catch let error as AppGroupStoreError {
            record("record_owner_claim_failed", [
                "reason": String(describing: error),
                "owner": owner,
                "session_id": sessionID,
            ])
            switch error {
            case let .leaseHeld(holder):
                throw RecordingOwnerClaimError.heldByAnotherOwner(holder)
            case .lockUnavailable, .defaultsUnavailable, .persistenceFailed, .leaseLost:
                throw RecordingOwnerClaimError.unavailable
            }
        } catch {
            record("record_owner_claim_failed", [
                "reason": String(describing: error),
                "owner": owner,
                "session_id": sessionID,
            ])
            throw RecordingOwnerClaimError.unavailable
        }
    }

    /// Removes the lease only when this process holds it.
    public func release() {
        do {
            guard let current = AppGroupOwnerLease.load(configuration, keys: keys) else {
                let defaults = configuration.defaults
                if defaults?.data(forKey: keys.record) != nil
                    || defaults?.string(forKey: keys.owner) != nil
                    || defaults?.string(forKey: keys.session) != nil
                    || defaults?.object(forKey: keys.savedAt) != nil {
                    record("record_owner_release_failed", [
                        "reason": "lease_unavailable",
                        "owner": owner,
                    ])
                }
                return
            }
            guard current.owner == owner else { return }
            guard try current.release(configuration, keys: keys) else {
                record("record_owner_release_failed", [
                    "reason": "lease_replaced",
                    "owner": owner,
                ])
                return
            }
            guard AppGroupOwnerLease.load(configuration, keys: keys) == nil else {
                throw AppGroupStoreError.persistenceFailed(key: keys.record)
            }
        } catch {
            record("record_owner_release_failed", [
                "reason": String(describing: error),
                "owner": owner,
            ])
        }
    }
}
