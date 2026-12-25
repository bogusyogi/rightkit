#if os(macOS)
import Darwin.membership
import Foundation

@objc protocol RightKitTrashServiceProtocol {
    func moveToTrash(paths: [String], forUser uid: UInt32, reply: @escaping ([[String: String]]) -> Void)
}

/// What a ``RightKitTrashService`` did with a batch or one of its paths, for the host's log.
public enum RightKitTrashServiceEvent: Sendable {
    case moved(path: String, target: String)
    /// `entries` of the moved item could not be given to the user.
    case ownershipIncomplete(target: String, entries: Int)
    case moveFailed(path: String, code: Int, reason: String)
    case batchRefused(uid: UInt32, items: Int)
    case itemRefused(path: String, reason: String)
}

public struct RightKitTrashServiceWords: Sendable {
    public let notYourTrash: String
    public let noFreeName: String
    public let ownershipIncomplete: @Sendable (_ target: String, _ entries: Int) -> String

    public init(
        notYourTrash: String, noFreeName: String,
        ownershipIncomplete: @escaping @Sendable (_ target: String, _ entries: Int) -> String
    ) {
        self.notYourTrash = notYourTrash
        self.noFreeName = noFreeName
        self.ownershipIncomplete = ownershipIncomplete
    }
}

/// The root helper's side: moves paths to the calling user's own Trash, one result per path, for clients
/// that satisfy a code signing requirement and run as a member of the `admin` group. Every path must pass
/// ``RightKitTrashPolicy``. Exits when for a while no connection was open and no batch was running.
public enum RightKitTrashService {
    /// The requirement for a client signed by team `teamID` with identifier `identifier`, under any of
    /// the team's certificates.
    public static func clientRequirement(teamID: String, identifier: String) -> String {
        "anchor apple generic and certificate leaf[subject.OU] = \"\(teamID)\" and identifier \"\(identifier)\""
    }

    /// Never returns. `refusal` adds the host's reasons why a path may not be moved, or nil; it cannot
    /// allow what `policy` refuses.
    public static func run(
        machService: String, clientRequirement: String, idleExit: TimeInterval = 15,
        words: RightKitTrashServiceWords, refusal: @escaping @Sendable (String) -> String?,
        policy: RightKitTrashPolicy = RightKitTrashPolicy(),
        event: @escaping @Sendable (RightKitTrashServiceEvent) -> Void
    ) -> Never {
        let idle = IdleExit(delay: idleExit) { exit(0) }
        let delegate = Delegate(idle: idle) {
            Batch(callerUID: $0, words: words, refusal: refusal, event: event, policy: policy, idle: idle)
        }
        let listener = NSXPCListener(machServiceName: machService)
        listener.setConnectionCodeSigningRequirement(clientRequirement)
        listener.delegate = delegate
        listener.resume()
        RunLoop.main.run()
        withExtendedLifetime((delegate, listener)) {}
        exit(0)
    }

    static func result(_ path: String, _ status: String, _ detail: String = "") -> [String: String] {
        ["path": path, "status": status, "detail": detail]
    }

    /// Whether `uid` is in the `admin` group, asked of the system's membership service.
    static func isAdministrator(_ uid: uid_t) -> Bool {
        var user = [UInt8](repeating: 0, count: 16)
        var admins = [UInt8](repeating: 0, count: 16)
        var member: Int32 = 0
        guard mbr_uid_to_uuid(uid, &user) == 0, mbr_gid_to_uuid(80, &admins) == 0,
              mbr_check_membership(&user, &admins, &member) == 0 else { return false }
        return member == 1
    }

    final class Batch: NSObject, RightKitTrashServiceProtocol {
        private let callerUID: uid_t
        private let words: RightKitTrashServiceWords
        private let refusal: @Sendable (String) -> String?
        private let event: @Sendable (RightKitTrashServiceEvent) -> Void
        private let policy: RightKitTrashPolicy
        private let administrator: @Sendable (uid_t) -> Bool
        private let trashDirectory: @Sendable (uid_t) -> (path: String, gid: gid_t)?
        private let idle: IdleExit?

        init(
            callerUID: uid_t, words: RightKitTrashServiceWords, refusal: @escaping @Sendable (String) -> String?,
            event: @escaping @Sendable (RightKitTrashServiceEvent) -> Void,
            policy: RightKitTrashPolicy = RightKitTrashPolicy(),
            administrator: @escaping @Sendable (uid_t) -> Bool = { RightKitTrashService.isAdministrator($0) },
            trashDirectory: @escaping @Sendable (uid_t) -> (path: String, gid: gid_t)? = {
                RightKitTrashMover.trashDirectory(forUser: $0)
            },
            idle: IdleExit? = nil
        ) {
            self.callerUID = callerUID
            self.words = words
            self.refusal = refusal
            self.event = event
            self.policy = policy
            self.administrator = administrator
            self.trashDirectory = trashDirectory
            self.idle = idle
        }

        func moveToTrash(paths: [String], forUser uid: UInt32, reply: @escaping ([[String: String]]) -> Void) {
            // Held until the batch ends, whether or not the client is still connected.
            idle?.hold()
            defer { idle?.release() }
            guard uid == callerUID, administrator(callerUID), let trash = trashDirectory(uid) else {
                event(.batchRefused(uid: uid, items: paths.count))
                reply(paths.map { result($0, "refused", words.notYourTrash) })
                return
            }
            reply(paths.map { path in
                if let why = reason(against: path) {
                    event(.itemRefused(path: path, reason: why))
                    return result(path, "refused", why)
                }
                return move(path, toTrash: trash.path, uid: uid, gid: trash.gid)
            })
        }

        /// The host's reason why `path` may not be moved, else the policy's.
        private func reason(against path: String) -> String? {
            refusal(path) ?? policy.refusal(for: path).map { "policy: \($0)" }
        }

        private func move(_ path: String, toTrash trash: String, uid: uid_t, gid: gid_t) -> [String: String] {
            // Asked again about the folder the mover opened, which need not be the one checked by name.
            switch RightKitTrashMover.move(
                path, toTrash: trash, uid: uid, gid: gid, refusal: { reason(against: $0) }
            ) {
            case .moved(let target, let failed):
                event(.moved(path: path, target: target))
                guard failed > 0 else { return result(path, "moved", target) }
                event(.ownershipIncomplete(target: target, entries: failed))
                return result(path, "moved", words.ownershipIncomplete(target, failed))
            case .failed(let code, let reason):
                event(.moveFailed(path: path, code: code, reason: reason))
                return result(path, "refused", reason)
            case .noFreeName:
                return result(path, "refused", words.noFreeName)
            }
        }
    }

    /// Calls `expired` once nothing has held the service up for `delay`. An open connection holds it,
    /// and so does a running batch, which outlives its connection when the client stops waiting.
    final class IdleExit: @unchecked Sendable {
        private let delay: TimeInterval
        private let queue: DispatchQueue
        private let expired: @Sendable () -> Void
        private let lock = NSLock()
        private var holds = 0
        private var pending: DispatchWorkItem?

        init(delay: TimeInterval, queue: DispatchQueue = .main, expired: @escaping @Sendable () -> Void) {
            self.delay = delay
            self.queue = queue
            self.expired = expired
        }

        func hold() {
            lock.withLock {
                holds += 1
                pending?.cancel()
                pending = nil
            }
        }

        func release() {
            lock.withLock {
                holds -= 1
                guard holds == 0 else { return }
                let work = DispatchWorkItem { [self] in
                    // Looked at again here: a hold may have arrived after this work started.
                    lock.withLock { if holds == 0 { expired() } }
                }
                pending = work
                queue.asyncAfter(deadline: .now() + delay, execute: work)
            }
        }
    }

    private final class Delegate: NSObject, NSXPCListenerDelegate, @unchecked Sendable {
        private let idle: IdleExit
        private let batch: (uid_t) -> Batch

        init(idle: IdleExit, batch: @escaping (uid_t) -> Batch) {
            self.idle = idle
            self.batch = batch
        }

        func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
            connection.exportedInterface = NSXPCInterface(with: RightKitTrashServiceProtocol.self)
            connection.exportedObject = batch(connection.effectiveUserIdentifier)
            idle.hold()
            connection.invalidationHandler = { [idle] in idle.release() }
            connection.resume()
            return true
        }
    }
}

/// The app's side of ``RightKitTrashService``.
public enum RightKitTrashClient {
    public enum Outcome: Equatable, Sendable {
        /// The paths the helper moved to this user's Trash; every other path stayed.
        case answered(moved: [String])
        /// No answer came: any of the paths may have been moved, and the helper may still be moving
        /// them. Look at the paths before saying what happened, and do not send them again at once.
        case unknownStillRunning
    }

    /// Asks the helper to move `paths` to this user's Trash. ``Outcome/unknownStillRunning`` when it
    /// does not answer within `timeout` or the connection fails, which includes a helper that is not
    /// installed or does not satisfy `helperRequirement`.
    public static func move(
        _ paths: [String], machService: String, helperRequirement: String, timeout: TimeInterval = 60
    ) async -> Outcome {
        let connection = NSXPCConnection(machServiceName: machService, options: .privileged)
        connection.setCodeSigningRequirement(helperRequirement)
        return await send(paths, over: connection, timeout: timeout)
    }

    /// Sends one batch over `connection`, not yet resumed, and invalidates it.
    static func send(_ paths: [String], over connection: NSXPCConnection, timeout: TimeInterval) async -> Outcome {
        await withCheckedContinuation { continuation in
            let call = Call(continuation, connection)
            connection.remoteObjectInterface = NSXPCInterface(with: RightKitTrashServiceProtocol.self)
            connection.resume()
            let proxy = connection.remoteObjectProxyWithErrorHandler { _ in call.finish(.unknownStillRunning) }
                as? RightKitTrashServiceProtocol
            guard let proxy else { call.finish(.answered(moved: [])); return }
            proxy.moveToTrash(paths: paths, forUser: UInt32(getuid())) { rows in
                call.finish(.answered(moved: rows.filter { $0["status"] == "moved" }.compactMap { $0["path"] }))
            }
            DispatchQueue.global().asyncAfter(deadline: .now() + timeout) { call.finish(.unknownStillRunning) }
        }
    }

    private final class Call: @unchecked Sendable {
        private let lock = NSLock()
        private var continuation: CheckedContinuation<Outcome, Never>?
        private var connection: NSXPCConnection?

        init(_ continuation: CheckedContinuation<Outcome, Never>, _ connection: NSXPCConnection) {
            self.continuation = continuation
            self.connection = connection
        }

        func finish(_ outcome: Outcome) {
            lock.lock()
            let pending = continuation
            continuation = nil
            let link = connection
            connection = nil
            lock.unlock()
            link?.invalidate()
            pending?.resume(returning: outcome)
        }
    }
}
#endif
